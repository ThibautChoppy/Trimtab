//! Détection de communautés Louvain multi-niveaux, métriques structurelles (PageRank, Fan-In/Out, Îlots)
//! et nommage automatique TF-IDF des territoires (V1.4, D015).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

const DAMPING: f64 = 0.85;
const PAGERANK_ITERS: usize = 20;

/// Résultat d'une partition en communautés Louvain.
#[derive(Debug, Clone, PartialEq)]
pub struct LouvainResult {
    pub assignments: Vec<usize>,
    pub community_count: usize,
    pub modularity: f64,
}

/// Métriques structurelles calculées sur le graphe orienté complet.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphStructuralMetrics {
    pub fan_in: Vec<usize>,
    pub fan_out: Vec<usize>,
    pub pagerank: Vec<f64>,
    pub island_id: Vec<usize>,
    pub island_size: Vec<usize>,
}

/// Étiquette automatique TF-IDF d'une communauté/territoire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunityAutoLabel {
    pub community_id: usize,
    pub label: String,
    pub keywords: Vec<String>,
}

/// Détecte les communautés via l'algorithme de Louvain multi-niveaux déterministe.
/// `edges` contient des arêtes non orientées `(u, v, weight)`.
pub fn detect_louvain_communities(
    node_count: usize,
    edges: &[(usize, usize, f64)],
    max_communities: usize,
) -> LouvainResult {
    if node_count == 0 {
        return LouvainResult {
            assignments: Vec::new(),
            community_count: 0,
            modularity: 0.0,
        };
    }
    if node_count == 1 || edges.is_empty() {
        return LouvainResult {
            assignments: (0..node_count)
                .map(|i| i.min(max_communities.saturating_sub(1)))
                .collect(),
            community_count: node_count.min(max_communities.max(1)),
            modularity: 0.0,
        };
    }

    let mut cur_n = node_count;
    let mut cur_adj = build_sym_adj(cur_n, edges);
    let mut node_to_root: Vec<usize> = (0..node_count).collect();
    let mut final_modularity = 0.0_f64;

    for _level in 0..4 {
        let m2: f64 = cur_adj
            .iter()
            .flat_map(|row| row.iter().map(|&(_, w)| w))
            .sum();
        if m2 <= 1e-12 {
            break;
        }

        let (local_comm, improved) = louvain_phase_one(cur_n, &cur_adj, m2);
        let (renumbered, next_n) = canonical_renumber(&local_comm);

        // Met à jour la correspondance depuis les nœuds initiaux.
        for slot in &mut node_to_root {
            if let Some(&mapped) = renumbered.get(*slot) {
                *slot = mapped;
            }
        }

        final_modularity = compute_modularity(&cur_adj, &renumbered, m2);
        if !improved || next_n == cur_n || next_n <= 1 {
            break;
        }

        cur_adj = contract_graph(next_n, &cur_adj, &renumbered);
        cur_n = next_n;
    }

    // Re-canonise par taille décroissante, puis plafonne à `max_communities` en fusionnant les micro-groupes.
    let (mut assignments, mut count) = sort_communities_by_size(&node_to_root);
    if max_communities >= 2 && count > max_communities {
        let orig_adj = build_sym_adj(node_count, edges);
        (assignments, count) =
            merge_excess_communities(&orig_adj, &assignments, count, max_communities);
    }

    LouvainResult {
        assignments,
        community_count: count,
        modularity: (final_modularity * 10_000.0).round() / 10_000.0,
    }
}

/// Calcule `fan_in`, `fan_out`, `PageRank` et composantes connexes (`island_id` / `island_size`).
pub fn compute_graph_metrics(
    node_count: usize,
    directed_edges: &[(usize, usize)],
) -> GraphStructuralMetrics {
    let mut fan_in = vec![0usize; node_count];
    let mut fan_out = vec![0usize; node_count];
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    let mut parent: Vec<usize> = (0..node_count).collect();

    for &(u, v) in directed_edges {
        if u >= node_count || v >= node_count || u == v {
            continue;
        }
        if let Some(slot) = fan_out.get_mut(u) {
            *slot += 1;
        }
        if let Some(slot) = fan_in.get_mut(v) {
            *slot += 1;
        }
        if let Some(list) = outgoing.get_mut(u) {
            list.push(v);
        }
        dsu_union(&mut parent, u, v);
    }

    // Îlots connexes
    let mut root_to_island: HashMap<usize, usize> = HashMap::new();
    let mut raw_island = vec![0usize; node_count];
    let mut sizes_vec: Vec<usize> = Vec::new();
    for i in 0..node_count {
        let r = dsu_find(&mut parent, i);
        let isl = if let Some(&id) = root_to_island.get(&r) {
            id
        } else {
            let next_id = sizes_vec.len();
            root_to_island.insert(r, next_id);
            sizes_vec.push(0);
            next_id
        };
        if let Some(s) = sizes_vec.get_mut(isl) {
            *s += 1;
        }
        if let Some(slot) = raw_island.get_mut(i) {
            *slot = isl;
        }
    }
    let island_size: Vec<usize> = raw_island
        .iter()
        .map(|&isl| sizes_vec.get(isl).copied().unwrap_or(1))
        .collect();

    // PageRank itératif
    let mut pr = if node_count > 0 {
        vec![1.0 / (node_count as f64); node_count]
    } else {
        Vec::new()
    };
    let mut next_pr = vec![0.0_f64; node_count];
    let base = (1.0 - DAMPING) / (node_count.max(1) as f64);

    for _ in 0..PAGERANK_ITERS {
        let mut dangling_sum = 0.0_f64;
        for (i, out_list) in outgoing.iter().enumerate() {
            if out_list.is_empty() {
                dangling_sum += pr.get(i).copied().unwrap_or(0.0);
            }
        }
        let dangling_share = DAMPING * dangling_sum / (node_count.max(1) as f64);
        next_pr.fill(base + dangling_share);

        for (u, out_list) in outgoing.iter().enumerate() {
            if out_list.is_empty() {
                continue;
            }
            let contrib = DAMPING * pr.get(u).copied().unwrap_or(0.0) / (out_list.len() as f64);
            for &v in out_list {
                if let Some(slot) = next_pr.get_mut(v) {
                    *slot += contrib;
                }
            }
        }
        std::mem::swap(&mut pr, &mut next_pr);
    }

    GraphStructuralMetrics {
        fan_in,
        fan_out,
        pagerank: pr,
        island_id: raw_island,
        island_size,
    }
}

/// Génère des étiquettes TF-IDF déterministes en français/technique pour chaque communauté.
pub fn label_communities_tfidf(
    community_texts: &BTreeMap<usize, Vec<String>>,
) -> Vec<CommunityAutoLabel> {
    if community_texts.is_empty() {
        return Vec::new();
    }
    let total_comms = community_texts.len() as f64;
    let mut tf_per_comm: BTreeMap<usize, HashMap<String, usize>> = BTreeMap::new();
    let mut doc_freq: HashMap<String, usize> = HashMap::new();

    for (&cid, docs) in community_texts {
        let mut tf: HashMap<String, usize> = HashMap::new();
        let mut seen_in_comm: BTreeSet<String> = BTreeSet::new();
        for text in docs {
            for tok in tokenize_identifier_text(text) {
                *tf.entry(tok.clone()).or_insert(0) += 1;
                seen_in_comm.insert(tok);
            }
        }
        for tok in seen_in_comm {
            *doc_freq.entry(tok).or_insert(0) += 1;
        }
        tf_per_comm.insert(cid, tf);
    }

    let mut out = Vec::with_capacity(community_texts.len());
    for (cid, tf) in tf_per_comm {
        let mut scored: Vec<(String, f64)> = tf
            .into_iter()
            .map(|(tok, cnt)| {
                let df = doc_freq.get(&tok).copied().unwrap_or(1) as f64;
                let idf = ((1.0 + total_comms) / (1.0 + df)).ln() + 1.0;
                let score = (1.0 + (cnt as f64).ln()) * idf;
                (tok, score)
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let keywords: Vec<String> = scored.into_iter().take(5).map(|(k, _)| k).collect();
        let label = if keywords.is_empty() {
            format!("Territoire #{cid}")
        } else {
            keywords
                .iter()
                .take(3)
                .map(|w| capitalize_word(w))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        out.push(CommunityAutoLabel {
            community_id: cid,
            label,
            keywords,
        });
    }
    out
}

/// Découpe un texte (nom qualifié, chemin, titre Markdown) en tokens sémantiques propres.
pub fn tokenize_identifier_text(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "src",
        "mod",
        "lib",
        "rs",
        "ts",
        "tsx",
        "js",
        "jsx",
        "py",
        "go",
        "java",
        "cs",
        "cpp",
        "hpp",
        "md",
        "fn",
        "pub",
        "impl",
        "struct",
        "enum",
        "trait",
        "class",
        "const",
        "type",
        "interface",
        "def",
        "func",
        "function",
        "method",
        "module",
        "new",
        "get",
        "set",
        "self",
        "this",
        "with",
        "from",
        "into",
        "for",
        "and",
        "the",
        "that",
        "les",
        "des",
        "une",
        "dans",
        "avec",
        "pour",
        "sur",
        "par",
        "est",
        "qui",
        "que",
        "default",
        "error",
        "result",
        "value",
        "data",
        "item",
        "list",
        "util",
        "utils",
        "helper",
        "helpers",
        "common",
        "core",
        "main",
        "index",
        "init",
        "test",
        "tests",
        "spec",
        "crates",
        "packages",
        "apps",
        "services",
    ];
    let mut tokens = Vec::new();
    for raw_part in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        if raw_part.is_empty() {
            continue;
        }
        // Découpe camelCase / PascalCase : "buildVectorMap" -> ["build", "vector", "map"]
        let mut start = 0usize;
        let bytes = raw_part.as_bytes();
        for idx in 1..bytes.len() {
            let prev = bytes.get(idx - 1).copied().unwrap_or(b'a');
            let cur = bytes.get(idx).copied().unwrap_or(b'a');
            if prev.is_ascii_lowercase() && cur.is_ascii_uppercase() {
                if let Some(sub) = raw_part.get(start..idx) {
                    push_clean_token(sub, STOP, &mut tokens);
                }
                start = idx;
            }
        }
        if let Some(tail) = raw_part.get(start..) {
            push_clean_token(tail, STOP, &mut tokens);
        }
    }
    tokens
}

fn push_clean_token(raw: &str, stop: &[&str], out: &mut Vec<String>) {
    let lower = raw.to_ascii_lowercase();
    if lower.len() < 3 || lower.chars().all(|c| c.is_ascii_digit()) {
        return;
    }
    if stop.contains(&lower.as_str()) {
        return;
    }
    out.push(lower);
}

fn capitalize_word(w: &str) -> String {
    let mut chars = w.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_uppercase().to_string();
    out.push_str(chars.as_str());
    out
}

fn build_sym_adj(node_count: usize, edges: &[(usize, usize, f64)]) -> Vec<Vec<(usize, f64)>> {
    let mut maps: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); node_count];
    for &(u, v, w) in edges {
        if u >= node_count || v >= node_count || u == v || !w.is_finite() || w <= 0.0 {
            continue;
        }
        if let Some(m) = maps.get_mut(u) {
            *m.entry(v).or_insert(0.0) += w;
        }
        if let Some(m) = maps.get_mut(v) {
            *m.entry(u).or_insert(0.0) += w;
        }
    }
    maps.into_iter().map(|m| m.into_iter().collect()).collect()
}

fn louvain_phase_one(n: usize, adj: &[Vec<(usize, f64)>], m2: f64) -> (Vec<usize>, bool) {
    let mut comm: Vec<usize> = (0..n).collect();
    let mut deg: Vec<f64> = adj
        .iter()
        .map(|row| row.iter().map(|&(_, w)| w).sum())
        .collect();
    let mut comm_tot = deg.clone();
    let mut any_improved = false;
    let mut neighbor_weights: HashMap<usize, f64> = HashMap::new();

    for _pass in 0..12 {
        let mut moved = false;
        for i in 0..n {
            let k_i = deg.get(i).copied().unwrap_or(0.0);
            if k_i <= 0.0 {
                continue;
            }
            let old_c = comm.get(i).copied().unwrap_or(i);
            let Some(neighbors) = adj.get(i) else {
                continue;
            };
            if neighbors.is_empty() {
                continue;
            }

            neighbor_weights.clear();
            for &(nb, w) in neighbors {
                if nb == i {
                    continue;
                }
                let nc = comm.get(nb).copied().unwrap_or(nb);
                *neighbor_weights.entry(nc).or_insert(0.0) += w;
            }

            if let Some(slot) = comm_tot.get_mut(old_c) {
                *slot = (*slot - k_i).max(0.0);
            }

            let mut best_c = old_c;
            let old_in = neighbor_weights.get(&old_c).copied().unwrap_or(0.0);
            let old_tot = comm_tot.get(old_c).copied().unwrap_or(0.0);
            let mut best_gain = old_in - (old_tot * k_i) / m2;

            let mut candidates: Vec<(usize, f64)> =
                neighbor_weights.iter().map(|(&c, &w)| (c, w)).collect();
            candidates.sort_by_key(|a| a.0);

            for (cand_c, k_i_in) in candidates {
                let tot_c = comm_tot.get(cand_c).copied().unwrap_or(0.0);
                let gain = k_i_in - (tot_c * k_i) / m2;
                if gain > best_gain + 1e-9 || ((gain - best_gain).abs() <= 1e-9 && cand_c < best_c)
                {
                    best_gain = gain;
                    best_c = cand_c;
                }
            }

            if let Some(slot) = comm_tot.get_mut(best_c) {
                *slot += k_i;
            }
            if best_c != old_c {
                if let Some(slot) = comm.get_mut(i) {
                    *slot = best_c;
                }
                moved = true;
                any_improved = true;
            }
        }
        if !moved {
            break;
        }
    }

    let _ = &mut deg;
    (comm, any_improved)
}

fn canonical_renumber(comm: &[usize]) -> (Vec<usize>, usize) {
    let mut map: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::with_capacity(comm.len());
    for &c in comm {
        let next_id = if let Some(&id) = map.get(&c) {
            id
        } else {
            let id = map.len();
            map.insert(c, id);
            id
        };
        out.push(next_id);
    }
    (out, map.len())
}

fn compute_modularity(adj: &[Vec<(usize, f64)>], comm: &[usize], m2: f64) -> f64 {
    if m2 <= 1e-12 {
        return 0.0;
    }
    let mut q = 0.0_f64;
    let mut deg = vec![0.0_f64; adj.len()];
    for (i, row) in adj.iter().enumerate() {
        let ci = comm.get(i).copied().unwrap_or(i);
        let mut d = 0.0_f64;
        for &(j, w) in row {
            d += w;
            if comm.get(j).copied().unwrap_or(j) == ci {
                q += w;
            }
        }
        if let Some(slot) = deg.get_mut(i) {
            *slot = d;
        }
    }
    let mut comm_tot: HashMap<usize, f64> = HashMap::new();
    for (i, &d) in deg.iter().enumerate() {
        let ci = comm.get(i).copied().unwrap_or(i);
        *comm_tot.entry(ci).or_insert(0.0) += d;
    }
    let sum_sq: f64 = comm_tot.values().map(|&t| t * t).sum();
    (q / m2) - (sum_sq / (m2 * m2))
}

fn contract_graph(
    next_n: usize,
    adj: &[Vec<(usize, f64)>],
    comm: &[usize],
) -> Vec<Vec<(usize, f64)>> {
    let mut maps: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); next_n];
    for (u, row) in adj.iter().enumerate() {
        let cu = comm.get(u).copied().unwrap_or(0);
        for &(v, w) in row {
            let cv = comm.get(v).copied().unwrap_or(0);
            if let Some(m) = maps.get_mut(cu) {
                *m.entry(cv).or_insert(0.0) += w;
            }
        }
    }
    maps.into_iter().map(|m| m.into_iter().collect()).collect()
}

fn sort_communities_by_size(assignments: &[usize]) -> (Vec<usize>, usize) {
    let mut counts: HashMap<usize, (usize, usize)> = HashMap::new();
    for (idx, &cid) in assignments.iter().enumerate() {
        let entry = counts.entry(cid).or_insert((0, idx));
        entry.0 += 1;
    }
    let mut order: Vec<(usize, usize, usize)> = counts
        .into_iter()
        .map(|(cid, (cnt, first_idx))| (cid, cnt, first_idx))
        .collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));

    let mut remap: HashMap<usize, usize> = HashMap::with_capacity(order.len());
    for (new_id, (old_id, _, _)) in order.iter().enumerate() {
        remap.insert(*old_id, new_id);
    }
    let out = assignments
        .iter()
        .map(|old| remap.get(old).copied().unwrap_or(0))
        .collect();
    (out, order.len())
}

fn merge_excess_communities(
    adj: &[Vec<(usize, f64)>],
    assignments: &[usize],
    count: usize,
    max_communities: usize,
) -> (Vec<usize>, usize) {
    let mut cur = assignments.to_vec();
    let keep = max_communities.max(2);

    // Regroupe les petites communautés >= keep dans leur voisine majeure la plus connectée,
    // ou dans la plus petite communauté majeure restante.
    let mut bridge_weights: Vec<HashMap<usize, f64>> = vec![HashMap::new(); count];
    for (u, row) in adj.iter().enumerate() {
        let cu = cur.get(u).copied().unwrap_or(0);
        if cu < keep {
            continue;
        }
        for &(v, w) in row {
            let cv = cur.get(v).copied().unwrap_or(0);
            if cv < keep {
                if let Some(m) = bridge_weights.get_mut(cu) {
                    *m.entry(cv).or_insert(0.0) += w;
                }
            }
        }
    }

    let fallback_target = keep - 1;
    let mut target_map = vec![0usize; count];
    for c in 0..count {
        if c < keep {
            if let Some(slot) = target_map.get_mut(c) {
                *slot = c;
            }
            continue;
        }
        let best = bridge_weights
            .get(c)
            .and_then(|m| {
                m.iter()
                    .max_by(|a, b| a.1.total_cmp(b.1).then_with(|| b.0.cmp(a.0)))
                    .map(|(&tc, _)| tc)
            })
            .unwrap_or(fallback_target);
        if let Some(slot) = target_map.get_mut(c) {
            *slot = best;
        }
    }

    for slot in &mut cur {
        *slot = target_map.get(*slot).copied().unwrap_or(fallback_target);
    }
    sort_communities_by_size(&cur)
}

fn dsu_find(parent: &mut [usize], mut x: usize) -> usize {
    while let Some(&p) = parent.get(x) {
        if p == x {
            return x;
        }
        let gp = parent.get(p).copied().unwrap_or(p);
        if let Some(slot) = parent.get_mut(x) {
            *slot = gp;
        }
        x = p;
    }
    x
}

fn dsu_union(parent: &mut [usize], a: usize, b: usize) {
    let ra = dsu_find(parent, a);
    let rb = dsu_find(parent, b);
    if ra != rb {
        if let Some(slot) = parent.get_mut(rb) {
            *slot = ra;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        compute_graph_metrics, detect_louvain_communities, label_communities_tfidf,
        tokenize_identifier_text,
    };

    #[test]
    fn louvain_finds_two_dense_cliques_connected_by_bridge() {
        // Deux cliques de 5 nœuds reliées par une seule arête faible (0 - 5).
        let mut edges = Vec::new();
        for i in 0..5 {
            for j in (i + 1)..5 {
                edges.push((i, j, 1.0));
                edges.push((i + 5, j + 5, 1.0));
            }
        }
        edges.push((0, 5, 0.2));

        let res = detect_louvain_communities(10, &edges, 12);
        assert_eq!(res.community_count, 2);
        assert!(res.modularity > 0.35);
        assert_eq!(res.assignments[0], res.assignments[1]);
        assert_eq!(res.assignments[5], res.assignments[6]);
        assert_ne!(res.assignments[0], res.assignments[5]);
    }

    #[test]
    fn graph_metrics_compute_pagerank_degrees_and_islands() {
        // Composante 1 : 0 -> 2, 1 -> 2 ; Composante 2 : 3 (isolé)
        let metrics = compute_graph_metrics(4, &[(0, 2), (1, 2)]);
        assert_eq!(metrics.fan_in, vec![0, 0, 2, 0]);
        assert_eq!(metrics.fan_out, vec![1, 1, 0, 0]);
        assert!(metrics.pagerank[2] > metrics.pagerank[0]);
        assert_eq!(metrics.island_id[0], metrics.island_id[2]);
        assert_ne!(metrics.island_id[0], metrics.island_id[3]);
        assert_eq!(metrics.island_size[0], 3);
        assert_eq!(metrics.island_size[3], 1);
    }

    #[test]
    fn tfidf_labeling_extracts_distinctive_domain_terms() {
        let mut map = BTreeMap::new();
        map.insert(
            0,
            vec![
                "src::security::oidc::verifyBearerToken".to_string(),
                "src::security::oidc::JwksCache".to_string(),
            ],
        );
        map.insert(
            1,
            vec![
                "src::codegraph::qdrant::scrollVectors".to_string(),
                "src::codegraph::qdrant::QdrantClient".to_string(),
            ],
        );
        let labels = label_communities_tfidf(&map);
        assert_eq!(labels.len(), 2);
        assert!(labels[0].keywords.contains(&"oidc".to_string()));
        assert!(labels[1].keywords.contains(&"qdrant".to_string()));
        assert!(tokenize_identifier_text("camelCaseToken::my_fn").contains(&"camel".to_string()));
    }
}
