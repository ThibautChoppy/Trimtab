//! Graphe k-NN cosinus (exact ou IVF + rerank cosinus) et projection UMAP 2D/3D en Rust pur (V1.4, D015).
//!
//! Propriétés :
//! - Aucune dépendance externe lourde, zéro `unsafe`, zéro indexation paniquante ;
//! - Initialisation spectrale alignée sur PCA (permettant un morphing visuel fluide PCA <-> UMAP) ;
//! - Déterminisme strict (PRNG SplitMix64 à graine fixe, ordre canonique des arêtes).

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

use serde::{Deserialize, Serialize};

use crate::codegraph::pca::{normalize_coords_isotropic_3d, QuantizedUnitVectors};

const UMAP_A: f64 = 1.5769;
const UMAP_B: f64 = 0.8951;
const NEG_SAMPLE_RATE: usize = 5;
const GRAD_CLIP: f64 = 4.0;
const EPS: f64 = 1e-6;

/// Voisin dans le graphe k-NN cosinus.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KnnNeighbor {
    pub idx: usize,
    pub sim: f32,
    pub dist: f32,
}

/// Arête symétrisée issue de l'ensemble simplicial flou UMAP.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuzzyEdge {
    pub u: usize,
    pub v: usize,
    pub weight: f64,
    pub cosine_sim: f32,
}

/// Résultat complet d'un calcul de manifold UMAP 2D & 3D + graphe k-NN cosinus.
#[derive(Debug, Clone)]
pub struct UmapManifoldResult {
    pub coords_2d: Vec<[f64; 2]>,
    pub coords_3d: Vec<[f64; 3]>,
    pub fuzzy_edges: Vec<FuzzyEdge>,
}

#[derive(Debug, Clone, Copy)]
struct HeapItem {
    idx: usize,
    sim: f32,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.idx == other.idx && self.sim.to_bits() == other.sim.to_bits()
    }
}
impl Eq for HeapItem {}

/// Ordre inversé pour utiliser `BinaryHeap` comme min-heap sur la similarité.
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .sim
            .total_cmp(&self.sim)
            .then_with(|| other.idx.cmp(&self.idx))
    }
}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Construit le graphe k-NN cosinus sur `vecs`.
/// - Pour `N <= 1600` (ou sans sous-espace), calcul exact complet ;
/// - Pour `N > 1600`, clustering sphérique K-Means IVF sur `subspace_z` puis rerank cosinus exact 4096d.
pub fn build_cosine_knn(
    vecs: &QuantizedUnitVectors,
    subspace_z: &[f32],
    sub_dim: usize,
    k: usize,
) -> Vec<Vec<KnnNeighbor>> {
    let n = vecs.len();
    if n <= 1 || k == 0 {
        return vec![Vec::new(); n];
    }
    let eff_k = k.min(n.saturating_sub(1)).clamp(1, 32);

    if n <= 1600 || sub_dim == 0 || subspace_z.len() != n.saturating_mul(sub_dim) {
        return build_exact_knn(vecs, eff_k);
    }

    build_ivf_reranked_knn(vecs, subspace_z, sub_dim, eff_k)
}

fn build_exact_knn(vecs: &QuantizedUnitVectors, k: usize) -> Vec<Vec<KnnNeighbor>> {
    let n = vecs.len();
    let mut heaps: Vec<BinaryHeap<HeapItem>> =
        (0..n).map(|_| BinaryHeap::with_capacity(k + 1)).collect();

    for i in 0..n {
        for j in (i + 1)..n {
            let sim = vecs.cosine(i, j);
            push_top_k(&mut heaps, i, HeapItem { idx: j, sim }, k);
            push_top_k(&mut heaps, j, HeapItem { idx: i, sim }, k);
        }
    }

    heaps_to_sorted_neighbors(heaps)
}

fn build_ivf_reranked_knn(
    vecs: &QuantizedUnitVectors,
    subspace_z: &[f32],
    sub_dim: usize,
    k: usize,
) -> Vec<Vec<KnnNeighbor>> {
    let n = vecs.len();
    // Normalise L2 chaque vecteur du sous-espace pour K-Means sphérique rapide.
    let mut z_unit = vec![0.0_f32; n.saturating_mul(sub_dim)];
    for (dst, src) in z_unit
        .chunks_exact_mut(sub_dim)
        .zip(subspace_z.chunks_exact(sub_dim))
    {
        normalize_row_into(src, dst);
    }

    let n_clusters = ((n as f64).sqrt().round() as usize).clamp(24, 160).min(n);
    let (centroids, assignments) = spherical_kmeans(&z_unit, n, sub_dim, n_clusters);

    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); n_clusters];
    for (pt_idx, &cid) in assignments.iter().enumerate() {
        if let Some(bucket) = buckets.get_mut(cid) {
            bucket.push(pt_idx);
        }
    }

    let nprobe = 12.min(n_clusters);
    let candidate_cap = (k * 3).clamp(24, 96);
    let mut result = Vec::with_capacity(n);
    let mut cluster_scores = Vec::with_capacity(n_clusters);

    for i in 0..n {
        let Some(zi) = z_unit.get(i * sub_dim..(i + 1) * sub_dim) else {
            result.push(Vec::new());
            continue;
        };

        cluster_scores.clear();
        for (cid, cent) in centroids.chunks_exact(sub_dim).enumerate() {
            let s = dot_f32(zi, cent);
            cluster_scores.push((cid, s));
        }
        cluster_scores.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut cand_heap: BinaryHeap<HeapItem> = BinaryHeap::with_capacity(candidate_cap + 1);
        for &(cid, _) in cluster_scores.iter().take(nprobe) {
            let Some(members) = buckets.get(cid) else {
                continue;
            };
            for &m_idx in members {
                if m_idx == i {
                    continue;
                }
                let Some(zm) = z_unit.get(m_idx * sub_dim..(m_idx + 1) * sub_dim) else {
                    continue;
                };
                let approx_sim = dot_f32(zi, zm);
                if cand_heap.len() < candidate_cap {
                    cand_heap.push(HeapItem {
                        idx: m_idx,
                        sim: approx_sim,
                    });
                } else if let Some(min_top) = cand_heap.peek() {
                    if approx_sim > min_top.sim {
                        cand_heap.pop();
                        cand_heap.push(HeapItem {
                            idx: m_idx,
                            sim: approx_sim,
                        });
                    }
                }
            }
        }

        // Rerank cosinus exact dans l'espace complet (4096d quantifié i8).
        let mut exact_heap: BinaryHeap<HeapItem> = BinaryHeap::with_capacity(k + 1);
        for item in cand_heap {
            let sim = vecs.cosine(i, item.idx);
            if exact_heap.len() < k {
                exact_heap.push(HeapItem { idx: item.idx, sim });
            } else if let Some(min_top) = exact_heap.peek() {
                if sim > min_top.sim {
                    exact_heap.pop();
                    exact_heap.push(HeapItem { idx: item.idx, sim });
                }
            }
        }

        let mut list: Vec<KnnNeighbor> = exact_heap
            .into_iter()
            .map(|it| KnnNeighbor {
                idx: it.idx,
                sim: it.sim,
                dist: (1.0 - it.sim).clamp(0.0, 2.0),
            })
            .collect();
        list.sort_by(|a, b| a.dist.total_cmp(&b.dist).then_with(|| a.idx.cmp(&b.idx)));
        result.push(list);
    }

    result
}

fn push_top_k(heaps: &mut [BinaryHeap<HeapItem>], owner: usize, item: HeapItem, k: usize) {
    let Some(h) = heaps.get_mut(owner) else {
        return;
    };
    if h.len() < k {
        h.push(item);
    } else if let Some(min_top) = h.peek() {
        if item.sim > min_top.sim {
            h.pop();
            h.push(item);
        }
    }
}

fn heaps_to_sorted_neighbors(heaps: Vec<BinaryHeap<HeapItem>>) -> Vec<Vec<KnnNeighbor>> {
    heaps
        .into_iter()
        .map(|h| {
            let mut list: Vec<KnnNeighbor> = h
                .into_iter()
                .map(|it| KnnNeighbor {
                    idx: it.idx,
                    sim: it.sim,
                    dist: (1.0 - it.sim).clamp(0.0, 2.0),
                })
                .collect();
            list.sort_by(|a, b| a.dist.total_cmp(&b.dist).then_with(|| a.idx.cmp(&b.idx)));
            list
        })
        .collect()
}

fn spherical_kmeans(z_unit: &[f32], n: usize, dim: usize, k: usize) -> (Vec<f32>, Vec<usize>) {
    let mut centroids = vec![0.0_f32; k.saturating_mul(dim)];
    let stride = (n / k).max(1);
    for cid in 0..k {
        let src_idx = (cid * stride).min(n - 1);
        if let (Some(dst), Some(src)) = (
            centroids.get_mut(cid * dim..(cid + 1) * dim),
            z_unit.get(src_idx * dim..(src_idx + 1) * dim),
        ) {
            dst.copy_from_slice(src);
        }
    }

    let mut assignments = vec![0usize; n];
    let mut sums = vec![0.0_f32; k.saturating_mul(dim)];
    let mut counts = vec![0usize; k];

    for _ in 0..8 {
        sums.fill(0.0);
        counts.fill(0);
        for (i, row) in z_unit.chunks_exact(dim).enumerate() {
            let mut best_cid = 0usize;
            let mut best_sim = f32::NEG_INFINITY;
            for (cid, cent) in centroids.chunks_exact(dim).enumerate() {
                let s = dot_f32(row, cent);
                if s > best_sim {
                    best_sim = s;
                    best_cid = cid;
                }
            }
            if let Some(slot) = assignments.get_mut(i) {
                *slot = best_cid;
            }
            if let Some(c_slot) = counts.get_mut(best_cid) {
                *c_slot += 1;
            }
            if let Some(sum_row) = sums.get_mut(best_cid * dim..(best_cid + 1) * dim) {
                for (acc, &v) in sum_row.iter_mut().zip(row.iter()) {
                    *acc += v;
                }
            }
        }

        for cid in 0..k {
            let cnt = counts.get(cid).copied().unwrap_or(0);
            if cnt == 0 {
                continue;
            }
            if let (Some(sum_row), Some(cent_dst)) = (
                sums.get(cid * dim..(cid + 1) * dim),
                centroids.get_mut(cid * dim..(cid + 1) * dim),
            ) {
                normalize_row_into(sum_row, cent_dst);
            }
        }
    }

    (centroids, assignments)
}

/// Calcule les projections UMAP 2D et 3D à partir du graphe k-NN cosinus et de l'initialisation PCA 3D.
pub fn fit_umap_2d_3d(
    knn: &[Vec<KnnNeighbor>],
    pca_coords_3d: &[[f64; 3]],
    seed: u64,
) -> UmapManifoldResult {
    let n = knn.len();
    if n == 0 {
        return UmapManifoldResult {
            coords_2d: Vec::new(),
            coords_3d: Vec::new(),
            fuzzy_edges: Vec::new(),
        };
    }
    if n == 1 {
        return UmapManifoldResult {
            coords_2d: vec![[0.0, 0.0]],
            coords_3d: vec![[0.0, 0.0, 0.0]],
            fuzzy_edges: Vec::new(),
        };
    }

    let fuzzy_edges = compute_fuzzy_simplicial_set(knn);
    let init_3d = prepare_pca_init(pca_coords_3d, n);
    let init_2d: Vec<[f64; 2]> = init_3d.iter().map(|p| [p[0], p[1]]).collect();

    let n_epochs = if n <= 2000 {
        170
    } else if n <= 10_000 {
        115
    } else {
        85
    };

    let raw_2d = optimize_umap_2d(n, &fuzzy_edges, &init_2d, n_epochs, seed);
    let raw_3d = optimize_umap_3d(n, &fuzzy_edges, &init_3d, n_epochs, seed ^ 0xA5A5_5A5A);

    let norm_3d = normalize_coords_isotropic_3d(&raw_3d);
    let raw_2d_padded: Vec<[f64; 3]> = raw_2d.iter().map(|p| [p[0], p[1], 0.0]).collect();
    let norm_2d: Vec<[f64; 2]> = normalize_coords_isotropic_3d(&raw_2d_padded)
        .into_iter()
        .map(|p| [p[0], p[1]])
        .collect();

    UmapManifoldResult {
        coords_2d: norm_2d,
        coords_3d: norm_3d,
        fuzzy_edges,
    }
}

/// Projette une requête live (*out-of-sample*) dans la carte UMAP par noyau exponentiel sur ses top-K voisins.
pub fn project_out_of_sample_umap(
    neighbors: &[(usize, f32)],
    umap_coords_3d: &[[f64; 3]],
) -> [f64; 3] {
    if neighbors.is_empty() || umap_coords_3d.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    let mut acc = [0.0_f64; 3];
    let mut weight_sum = 0.0_f64;

    for &(idx, sim) in neighbors.iter().take(12) {
        let Some(pos) = umap_coords_3d.get(idx) else {
            continue;
        };
        let dist = f64::from((1.0 - sim).clamp(0.0, 2.0));
        let w = (-dist / 0.16).exp().max(1e-4);
        acc[0] += pos[0] * w;
        acc[1] += pos[1] * w;
        acc[2] += pos[2] * w;
        weight_sum += w;
    }

    if weight_sum <= 1e-12 {
        return [0.0, 0.0, 0.0];
    }
    [
        round_4(acc[0] / weight_sum),
        round_4(acc[1] / weight_sum),
        round_4(acc[2] / weight_sum),
    ]
}

fn compute_fuzzy_simplicial_set(knn: &[Vec<KnnNeighbor>]) -> Vec<FuzzyEdge> {
    let n = knn.len();
    let mut directed: Vec<Vec<(usize, f64, f32)>> = Vec::with_capacity(n);

    for neighbors in knn {
        if neighbors.is_empty() {
            directed.push(Vec::new());
            continue;
        }
        let target = (neighbors.len() as f64).log2().max(1.0);
        let rho = neighbors
            .iter()
            .map(|nb| f64::from(nb.dist))
            .filter(|&d| d > 1e-6)
            .fold(f64::INFINITY, f64::min);
        let rho = if rho.is_finite() { rho } else { 0.0 };

        let sigma = binary_search_sigma(neighbors, rho, target);
        let mut list = Vec::with_capacity(neighbors.len());
        for nb in neighbors {
            let d = f64::from(nb.dist);
            let p = if d <= rho {
                1.0
            } else {
                (-(d - rho) / sigma).exp()
            };
            list.push((nb.idx, p.clamp(0.0, 1.0), nb.sim));
        }
        directed.push(list);
    }

    // Symétrisation probabiliste : w_ij = p_{j|i} + p_{i|j} - p_{j|i} * p_{i|j}
    let mut lookup: Vec<std::collections::HashMap<usize, (f64, f32)>> = vec![Default::default(); n];
    for (i, list) in directed.iter().enumerate() {
        for &(j, p_ij, sim) in list {
            if i == j {
                continue;
            }
            let (u, v) = if i < j { (i, j) } else { (j, i) };
            if let Some(map) = lookup.get_mut(u) {
                let entry = map.entry(v).or_insert((0.0, sim));
                let combined = entry.0 + p_ij - entry.0 * p_ij;
                entry.0 = combined;
                if sim > entry.1 {
                    entry.1 = sim;
                }
            }
        }
    }

    let mut edges = Vec::new();
    for (u, map) in lookup.into_iter().enumerate() {
        let mut items: Vec<(usize, (f64, f32))> = map.into_iter().collect();
        items.sort_by_key(|a| a.0);
        for (v, (w, sim)) in items {
            if w > 1e-4 {
                edges.push(FuzzyEdge {
                    u,
                    v,
                    weight: w,
                    cosine_sim: sim,
                });
            }
        }
    }

    // Garantie d'un squelette connexe minimal si le graphe k-NN a plusieurs composantes.
    ensure_connected_components(n, &mut edges);
    edges
}

fn ensure_connected_components(n: usize, edges: &mut Vec<FuzzyEdge>) {
    if n <= 1 {
        return;
    }
    let mut parent: Vec<usize> = (0..n).collect();
    for e in edges.iter() {
        union(&mut parent, e.u, e.v);
    }
    let root0 = find(&mut parent, 0);
    let mut seen_roots = HashSet::new();
    seen_roots.insert(root0);
    for i in 1..n {
        let r = find(&mut parent, i);
        if seen_roots.insert(r) {
            edges.push(FuzzyEdge {
                u: 0,
                v: i,
                weight: 0.02,
                cosine_sim: 0.0,
            });
            union(&mut parent, 0, i);
        }
    }
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while let Some(&p) = parent.get(x) {
        if p == x {
            return x;
        }
        let grand = parent.get(p).copied().unwrap_or(p);
        if let Some(slot) = parent.get_mut(x) {
            *slot = grand;
        }
        x = p;
    }
    x
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let ra = find(parent, a);
    let rb = find(parent, b);
    if ra != rb {
        if let Some(slot) = parent.get_mut(rb) {
            *slot = ra;
        }
    }
}

fn binary_search_sigma(neighbors: &[KnnNeighbor], rho: f64, target: f64) -> f64 {
    let mut lo = 1e-4_f64;
    let mut hi = 64.0_f64;
    let mut mid = 1.0_f64;
    for _ in 0..18 {
        mid = 0.5 * (lo + hi);
        let mut sum = 0.0_f64;
        for nb in neighbors {
            let d = f64::from(nb.dist);
            if d <= rho {
                sum += 1.0;
            } else {
                sum += (-(d - rho) / mid).exp();
            }
        }
        if (sum - target).abs() < 1e-4 {
            break;
        }
        if sum > target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mid.max(1e-4)
}

fn prepare_pca_init(pca_coords: &[[f64; 3]], n: usize) -> Vec<[f64; 3]> {
    if pca_coords.len() != n {
        let mut out = Vec::with_capacity(n);
        let mut rng = 0x517C_C1B7_2722_0A95_u64;
        for _ in 0..n {
            out.push([
                (next_unit(&mut rng) - 0.5) * 10.0,
                (next_unit(&mut rng) - 0.5) * 10.0,
                (next_unit(&mut rng) - 0.5) * 10.0,
            ]);
        }
        return out;
    }
    let norm = normalize_coords_isotropic_3d(pca_coords);
    norm.into_iter()
        .enumerate()
        .map(|(idx, p)| {
            // Minuscule bruit déterministe pour décoller les points strictement superposés.
            let jx = (((idx % 13) as f64) - 6.0) * 1e-3;
            let jy = ((((idx / 13) % 13) as f64) - 6.0) * 1e-3;
            let jz = ((((idx / 169) % 13) as f64) - 6.0) * 1e-3;
            [p[0] * 8.0 + jx, p[1] * 8.0 + jy, p[2] * 8.0 + jz]
        })
        .collect()
}

fn optimize_umap_2d(
    n: usize,
    edges: &[FuzzyEdge],
    init: &[[f64; 2]],
    epochs: usize,
    seed: u64,
) -> Vec<[f64; 2]> {
    let mut coords: Vec<[f64; 2]> = init.to_vec();
    let mut rng = seed ^ 0x9E37_79B9_7F4A_7C15;
    let epochs_f = epochs.max(1) as f64;
    let max_step = if edges.len() > 200_000 { 2 } else { 1 };

    for epoch in 0..epochs {
        let alpha = (1.0 - (epoch as f64) / epochs_f).max(0.02);
        for (e_idx, edge) in edges.iter().enumerate() {
            // Sous-échantillonnage probabiliste/déterministe doux sur grands graphes
            if max_step > 1 && ((e_idx + epoch) % max_step != 0) && edge.weight < 0.35 {
                continue;
            }
            let (Some(&pu), Some(&pv)) = (coords.get(edge.u), coords.get(edge.v)) else {
                continue;
            };
            let dx = pu[0] - pv[0];
            let dy = pu[1] - pv[1];
            let dist_sq = (dx * dx + dy * dy).max(EPS);
            let grad_coeff = (-2.0 * UMAP_A * UMAP_B * dist_sq.powf(UMAP_B - 1.0))
                / (1.0 + UMAP_A * dist_sq.powf(UMAP_B));
            let w_step = alpha * edge.weight.clamp(0.1, 1.0);
            let gx = (grad_coeff * dx).clamp(-GRAD_CLIP, GRAD_CLIP) * w_step;
            let gy = (grad_coeff * dy).clamp(-GRAD_CLIP, GRAD_CLIP) * w_step;

            if let Some(slot_u) = coords.get_mut(edge.u) {
                slot_u[0] += gx;
                slot_u[1] += gy;
            }
            if let Some(slot_v) = coords.get_mut(edge.v) {
                slot_v[0] -= gx;
                slot_v[1] -= gy;
            }

            // Échantillons négatifs (répulsion)
            for _ in 0..NEG_SAMPLE_RATE {
                let neg = (next_u64(&mut rng) as usize) % n;
                if neg == edge.u {
                    continue;
                }
                let (Some(&cur_u), Some(&p_neg)) = (coords.get(edge.u), coords.get(neg)) else {
                    continue;
                };
                let rdx = cur_u[0] - p_neg[0];
                let rdy = cur_u[1] - p_neg[1];
                let r_sq = (rdx * rdx + rdy * rdy).max(EPS);
                let rep_coeff =
                    (2.0 * UMAP_B) / ((0.001 + r_sq) * (1.0 + UMAP_A * r_sq.powf(UMAP_B)));
                let rx = (rep_coeff * rdx).clamp(-GRAD_CLIP, GRAD_CLIP) * alpha;
                let ry = (rep_coeff * rdy).clamp(-GRAD_CLIP, GRAD_CLIP) * alpha;
                if let Some(slot_u) = coords.get_mut(edge.u) {
                    slot_u[0] += rx;
                    slot_u[1] += ry;
                }
            }
        }
    }
    coords
}

fn optimize_umap_3d(
    n: usize,
    edges: &[FuzzyEdge],
    init: &[[f64; 3]],
    epochs: usize,
    seed: u64,
) -> Vec<[f64; 3]> {
    let mut coords: Vec<[f64; 3]> = init.to_vec();
    let mut rng = seed ^ 0xBF58_476D_1CE4_E5B9;
    let epochs_f = epochs.max(1) as f64;
    let max_step = if edges.len() > 200_000 { 2 } else { 1 };

    for epoch in 0..epochs {
        let alpha = (1.0 - (epoch as f64) / epochs_f).max(0.02);
        for (e_idx, edge) in edges.iter().enumerate() {
            if max_step > 1 && ((e_idx + epoch) % max_step != 0) && edge.weight < 0.35 {
                continue;
            }
            let (Some(&pu), Some(&pv)) = (coords.get(edge.u), coords.get(edge.v)) else {
                continue;
            };
            let dx = pu[0] - pv[0];
            let dy = pu[1] - pv[1];
            let dz = pu[2] - pv[2];
            let dist_sq = (dx * dx + dy * dy + dz * dz).max(EPS);
            let grad_coeff = (-2.0 * UMAP_A * UMAP_B * dist_sq.powf(UMAP_B - 1.0))
                / (1.0 + UMAP_A * dist_sq.powf(UMAP_B));
            let w_step = alpha * edge.weight.clamp(0.1, 1.0);
            let gx = (grad_coeff * dx).clamp(-GRAD_CLIP, GRAD_CLIP) * w_step;
            let gy = (grad_coeff * dy).clamp(-GRAD_CLIP, GRAD_CLIP) * w_step;
            let gz = (grad_coeff * dz).clamp(-GRAD_CLIP, GRAD_CLIP) * w_step;

            if let Some(slot_u) = coords.get_mut(edge.u) {
                slot_u[0] += gx;
                slot_u[1] += gy;
                slot_u[2] += gz;
            }
            if let Some(slot_v) = coords.get_mut(edge.v) {
                slot_v[0] -= gx;
                slot_v[1] -= gy;
                slot_v[2] -= gz;
            }

            for _ in 0..NEG_SAMPLE_RATE {
                let neg = (next_u64(&mut rng) as usize) % n;
                if neg == edge.u {
                    continue;
                }
                let (Some(&cur_u), Some(&p_neg)) = (coords.get(edge.u), coords.get(neg)) else {
                    continue;
                };
                let rdx = cur_u[0] - p_neg[0];
                let rdy = cur_u[1] - p_neg[1];
                let rdz = cur_u[2] - p_neg[2];
                let r_sq = (rdx * rdx + rdy * rdy + rdz * rdz).max(EPS);
                let rep_coeff =
                    (2.0 * UMAP_B) / ((0.001 + r_sq) * (1.0 + UMAP_A * r_sq.powf(UMAP_B)));
                let rx = (rep_coeff * rdx).clamp(-GRAD_CLIP, GRAD_CLIP) * alpha;
                let ry = (rep_coeff * rdy).clamp(-GRAD_CLIP, GRAD_CLIP) * alpha;
                let rz = (rep_coeff * rdz).clamp(-GRAD_CLIP, GRAD_CLIP) * alpha;
                if let Some(slot_u) = coords.get_mut(edge.u) {
                    slot_u[0] += rx;
                    slot_u[1] += ry;
                    slot_u[2] += rz;
                }
            }
        }
    }
    coords
}

fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

fn normalize_row_into(src: &[f32], dst: &mut [f32]) {
    let mut norm_sq = 0.0_f64;
    for &v in src {
        let fv = f64::from(v);
        norm_sq += fv * fv;
    }
    let norm = norm_sq.sqrt();
    if !norm.is_finite() || norm <= 1e-12 {
        dst.fill(0.0);
        return;
    }
    let inv = 1.0 / norm;
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d = (f64::from(s) * inv) as f32;
    }
}

fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn next_unit(state: &mut u64) -> f64 {
    let v = next_u64(state) >> 11;
    (v as f64) / ((1_u64 << 53) as f64)
}

fn round_4(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() / 10_000.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::{build_cosine_knn, fit_umap_2d_3d, project_out_of_sample_umap};
    use crate::codegraph::pca::{fit_spectral_manifold_pca, QuantizedUnitVectors};

    #[test]
    fn umap_separates_clusters_in_2d_and_3d_deterministically() {
        let mut raw = Vec::new();
        for c in 0..3 {
            for j in 0..15 {
                let mut v = vec![0.0_f32; 64];
                v[c * 16] = 8.0;
                v[c * 16 + 1] = (j as f32) * 0.15;
                v[c * 16 + 2] = ((j % 4) as f32) * 0.2;
                raw.push(v);
            }
        }
        let qv = QuantizedUnitVectors::from_f32_rows(&raw);
        let pca = fit_spectral_manifold_pca(&qv, 24);
        let knn = build_cosine_knn(&qv, &pca.subspace_z, pca.subspace_dim, 6);
        assert_eq!(knn.len(), 45);
        assert!(knn[0][0].sim > 0.90);

        let u1 = fit_umap_2d_3d(&knn, &pca.coords_3d, 42);
        let u2 = fit_umap_2d_3d(&knn, &pca.coords_3d, 42);
        assert_eq!(u1.coords_2d, u2.coords_2d, "UMAP 2D doit être déterministe");
        assert_eq!(u1.coords_3d, u2.coords_3d, "UMAP 3D doit être déterministe");
        assert!(!u1.fuzzy_edges.is_empty());

        // Distance intra-cluster < distance inter-cluster
        let d_intra = dist2(u1.coords_2d[0], u1.coords_2d[1]);
        let d_inter = dist2(u1.coords_2d[0], u1.coords_2d[15]);
        assert!(
            d_intra < d_inter,
            "d_intra ({d_intra}) doit être < d_inter ({d_inter})"
        );

        let beacon = project_out_of_sample_umap(&[(0, 0.98), (1, 0.95)], &u1.coords_3d);
        let d_beacon = dist3(beacon, u1.coords_3d[0]);
        let d_far = dist3(beacon, u1.coords_3d[30]);
        assert!(d_beacon < d_far);
    }

    #[test]
    fn ivf_reranked_knn_matches_clusters_on_large_batch() {
        let n = 1850;
        let dim = 256;
        let mut qv = QuantizedUnitVectors::new(dim, n);
        let mut row = vec![0.0_f32; dim];
        for i in 0..n {
            row.fill(0.0);
            let cluster = i % 5;
            row[cluster * 32] = 6.0;
            row[cluster * 32 + 1] = ((i % 23) as f32) * 0.08;
            qv.push_f32(&row);
        }
        let pca = fit_spectral_manifold_pca(&qv, 32);
        let knn = build_cosine_knn(&qv, &pca.subspace_z, pca.subspace_dim, 8);
        assert_eq!(knn.len(), n);
        for (i, nbs) in knn.iter().enumerate().take(50) {
            assert_eq!(nbs.len(), 8);
            // Tous les plus proches voisins doivent appartenir au même cluster modulo 5.
            assert!(nbs.iter().all(|nb| nb.idx % 5 == i % 5 && nb.sim > 0.9));
        }
    }

    fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        (dx * dx + dy * dy).sqrt()
    }

    fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        let dz = a[2] - b[2];
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}
