//! Algèbre spectrale et projection PCA 2D/3D en Rust pur (V1.3–V1.4, D015).
//!
//! Propriétés garanties :
//! - Aucune crate d'algèbre lourde, aucun Python, zéro `unsafe`, zéro indexation paniquante ;
//! - Support des petits jeux (PCA matrix-free exacte) et des grands jeux 30 000+ × 4096d
//!   (quantification `i8` L2-normalisée + Randomized Subspace Iteration à empreinte RAM maîtrisée) ;
//! - Projection *out-of-sample* déterministe pour le Télescope Sémantique (*Live Query Beacon*).

use serde::{Deserialize, Serialize};

const MAX_POWER_ITERATIONS: usize = 64;
const CONVERGENCE_TOL: f64 = 1e-10;
const ZERO_NORM_EPS: f64 = 1e-14;
const DEFAULT_SUBSPACE_DIM: usize = 48;

/// Résultat d'une projection PCA 2D (conservé pour compatibilité V1.3).
#[derive(Debug, Clone, PartialEq)]
pub struct Pca2dResult {
    pub coords: Vec<[f64; 2]>,
    pub explained_variance: [f64; 2],
}

/// Base PCA 3D sérialisable pour projection *out-of-sample* (Live Query Beacon).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PcaBasis3d {
    pub dimensions: usize,
    pub normalize_l2: bool,
    pub mean: Vec<f32>,
    pub components: [Vec<f32>; 3],
    pub explained_variance: [f64; 3],
}

/// Résultat complet d'une analyse spectrale PCA 3D + sous-espace compact pour k-NN IVF.
#[derive(Debug, Clone)]
pub struct SpectralPcaResult {
    pub coords_3d: Vec<[f64; 3]>,
    pub basis: PcaBasis3d,
    /// Matrice `N × subspace_dim` centrée-projetée (vide si non requise).
    pub subspace_z: Vec<f32>,
    pub subspace_dim: usize,
}

/// Stockage mémoire ultra-compact de vecteurs L2-normalisés quantifiés en `i8` (4× moins de RAM).
#[derive(Debug, Clone)]
pub struct QuantizedUnitVectors {
    dim: usize,
    count: usize,
    scales: Vec<f32>,
    data: Vec<i8>,
}

impl QuantizedUnitVectors {
    pub fn new(dim: usize, capacity: usize) -> Self {
        Self {
            dim,
            count: 0,
            scales: Vec::with_capacity(capacity),
            data: Vec::with_capacity(capacity.saturating_mul(dim)),
        }
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Normalise L2 un vecteur `f32` puis le quantifie en `i8` avec facteur d'échelle individuel.
    pub fn push_f32(&mut self, raw: &[f32]) {
        if self.dim == 0 || raw.len() != self.dim {
            return;
        }
        let mut norm_sq = 0.0_f64;
        for &v in raw {
            let fv = f64::from(v);
            if fv.is_finite() {
                norm_sq += fv * fv;
            }
        }
        let norm = norm_sq.sqrt();
        if !norm.is_finite() || norm <= ZERO_NORM_EPS {
            self.scales.push(0.0);
            self.data.resize(self.data.len() + self.dim, 0);
            self.count += 1;
            return;
        }

        let inv_norm = 1.0 / norm;
        let mut max_abs = 0.0_f64;
        for &v in raw {
            let fv = f64::from(v);
            if fv.is_finite() {
                let a = (fv * inv_norm).abs();
                if a > max_abs {
                    max_abs = a;
                }
            }
        }
        if max_abs <= ZERO_NORM_EPS {
            self.scales.push(0.0);
            self.data.resize(self.data.len() + self.dim, 0);
            self.count += 1;
            return;
        }

        let scale = (max_abs / 127.0) as f32;
        let quant_mul = 127.0 / max_abs;
        self.scales.push(scale);
        for &v in raw {
            let fv = f64::from(v);
            let unit = if fv.is_finite() { fv * inv_norm } else { 0.0 };
            let q = (unit * quant_mul).round().clamp(-127.0, 127.0) as i8;
            self.data.push(q);
        }
        self.count += 1;
    }

    /// Construit un conteneur quantifié depuis une tranche de vecteurs `f32`.
    pub fn from_f32_rows(vectors: &[Vec<f32>]) -> Self {
        let dim = vectors.first().map_or(0, Vec::len);
        let mut out = Self::new(dim, vectors.len());
        for row in vectors {
            if row.len() == dim {
                out.push_f32(row);
            }
        }
        out
    }

    pub fn row_i8(&self, idx: usize) -> Option<&[i8]> {
        if idx >= self.count || self.dim == 0 {
            return None;
        }
        let start = idx.checked_mul(self.dim)?;
        let end = start.checked_add(self.dim)?;
        self.data.get(start..end)
    }

    pub fn scale(&self, idx: usize) -> f32 {
        self.scales.get(idx).copied().unwrap_or(0.0)
    }

    /// Déquantifie une ligne vers un buffer `f32` pré-alloué (zéro allocation).
    pub fn decode_into(&self, idx: usize, dst: &mut [f32]) -> bool {
        let Some(row) = self.row_i8(idx) else {
            return false;
        };
        if dst.len() != self.dim {
            return false;
        }
        let s = self.scale(idx);
        for (d, &q) in dst.iter_mut().zip(row.iter()) {
            *d = f32::from(q) * s;
        }
        true
    }

    /// Similarité cosinus entre deux vecteurs stockés (`[-1.0, 1.0]`).
    pub fn cosine(&self, a: usize, b: usize) -> f32 {
        let (Some(ra), Some(rb)) = (self.row_i8(a), self.row_i8(b)) else {
            return 0.0;
        };
        let sa = self.scale(a);
        let sb = self.scale(b);
        if sa == 0.0 || sb == 0.0 {
            return 0.0;
        }
        let dot_i32: i32 = ra
            .iter()
            .zip(rb.iter())
            .map(|(&x, &y)| i32::from(x) * i32::from(y))
            .sum();
        ((dot_i32 as f32) * sa * sb).clamp(-1.0, 1.0)
    }

    /// Similarité cosinus entre un vecteur stocké et un vecteur requête `f32` déjà L2-normalisé.
    pub fn cosine_with_unit_f32(&self, idx: usize, query_unit: &[f32]) -> f32 {
        let Some(row) = self.row_i8(idx) else {
            return 0.0;
        };
        let s = self.scale(idx);
        if s == 0.0 || query_unit.len() != self.dim {
            return 0.0;
        }
        let dot: f32 = row
            .iter()
            .zip(query_unit.iter())
            .map(|(&q, &v)| f32::from(q) * v)
            .sum();
        (dot * s).clamp(-1.0, 1.0)
    }
}

/// Normalise L2 un vecteur `f32` (renvoie un vecteur nul si la norme est nulle).
pub fn l2_normalize_f32(raw: &[f32]) -> Vec<f32> {
    let mut norm_sq = 0.0_f64;
    for &v in raw {
        let fv = f64::from(v);
        if fv.is_finite() {
            norm_sq += fv * fv;
        }
    }
    let norm = norm_sq.sqrt();
    if !norm.is_finite() || norm <= ZERO_NORM_EPS {
        return vec![0.0_f32; raw.len()];
    }
    let inv = 1.0 / norm;
    raw.iter()
        .map(|&v| {
            let fv = f64::from(v);
            if fv.is_finite() {
                (fv * inv) as f32
            } else {
                0.0
            }
        })
        .collect()
}

/// Projette un ensemble de vecteurs de même dimension `D` sur leurs 2 premières composantes principales.
pub fn project_pca_2d(vectors: &[Vec<f32>]) -> Pca2dResult {
    let n = vectors.len();
    if n == 0 {
        return Pca2dResult {
            coords: Vec::new(),
            explained_variance: [0.0, 0.0],
        };
    }

    let dim = vectors.first().map_or(0, Vec::len);
    if dim == 0 || n == 1 {
        return Pca2dResult {
            coords: vec![[0.0, 0.0]; n],
            explained_variance: [0.0, 0.0],
        };
    }

    let mut mean = vec![0.0_f64; dim];
    for row in vectors {
        for (m, &val) in mean.iter_mut().zip(row.iter()) {
            let v = f64::from(val);
            if v.is_finite() {
                *m += v;
            }
        }
    }
    let inv_n = 1.0 / (n as f64);
    for m in &mut mean {
        *m *= inv_n;
    }

    let mut centered = vec![0.0_f32; n.saturating_mul(dim)];
    let mut total_variance = 0.0_f64;
    for (row_dst, row_src) in centered.chunks_exact_mut(dim).zip(vectors.iter()) {
        for ((dst, &src), &m) in row_dst.iter_mut().zip(row_src.iter()).zip(mean.iter()) {
            let raw = f64::from(src);
            let c = if raw.is_finite() { raw - m } else { 0.0 };
            total_variance += c * c;
            *dst = c as f32;
        }
    }

    if !total_variance.is_finite() || total_variance <= ZERO_NORM_EPS {
        return Pca2dResult {
            coords: vec![[0.0, 0.0]; n],
            explained_variance: [0.0, 0.0],
        };
    }

    let (mut v1, lambda1) = power_iterate(&centered, n, dim, &[]);
    canonicalize_sign(&mut v1);

    let (v2, lambda2) = if dim > 1 && total_variance > lambda1 + ZERO_NORM_EPS {
        let (mut vec2, eig2) = power_iterate(&centered, n, dim, std::slice::from_ref(&v1));
        canonicalize_sign(&mut vec2);
        (vec2, eig2)
    } else {
        (vec![0.0_f64; dim], 0.0_f64)
    };

    let mut coords = Vec::with_capacity(n);
    for row in centered.chunks_exact(dim) {
        let x = dot_f32_f64(row, &v1);
        let y = dot_f32_f64(row, &v2);
        coords.push([sanitize_f64(x), sanitize_f64(y)]);
    }

    let var1 = (lambda1 / total_variance).clamp(0.0, 1.0);
    let var2 = (lambda2 / total_variance).clamp(0.0, (1.0 - var1).max(0.0));

    Pca2dResult {
        coords,
        explained_variance: [round_4(var1), round_4(var2)],
    }
}

/// Calcule la PCA 3D + sous-espace spectral compact (`subspace_z`) sur des vecteurs unitaires quantifiés `i8`.
/// Adapte automatiquement l'algorithme : exact pour petits jeux / faibles dims,
/// Randomized Subspace Iteration (`O(N·D·R)`) pour grands jeux 30 000+ × 4096d.
pub fn fit_spectral_manifold_pca(
    vecs: &QuantizedUnitVectors,
    requested_subspace: usize,
) -> SpectralPcaResult {
    let n = vecs.len();
    let dim = vecs.dim();
    if n == 0 || dim == 0 {
        return empty_spectral_result(n, dim);
    }

    let mean = compute_mean_quantized(vecs);
    let total_variance = compute_total_variance_quantized(vecs, &mean);
    if !total_variance.is_finite() || total_variance <= ZERO_NORM_EPS || n == 1 {
        let mean_f32: Vec<f32> = mean.iter().map(|&v| v as f32).collect();
        return SpectralPcaResult {
            coords_3d: vec![[0.0, 0.0, 0.0]; n],
            basis: PcaBasis3d {
                dimensions: dim,
                normalize_l2: true,
                mean: mean_f32,
                components: [vec![0.0; dim], vec![0.0; dim], vec![0.0; dim]],
                explained_variance: [0.0, 0.0, 0.0],
            },
            subspace_z: Vec::new(),
            subspace_dim: 0,
        };
    }

    // Seuil D015 : si la matrice centrée f32 <= 28 Mo, calcul exact direct (ex. N<=1600 à 4096d ou D<=256).
    let centered_bytes = n.saturating_mul(dim).saturating_mul(4);
    if centered_bytes <= 28 * 1024 * 1024 {
        return fit_exact_3d(vecs, &mean, total_variance);
    }

    let r = requested_subspace
        .clamp(16, DEFAULT_SUBSPACE_DIM.max(requested_subspace).min(64))
        .min(dim)
        .min(n.saturating_sub(1).max(1));
    fit_randomized_subspace_3d(vecs, &mean, total_variance, r)
}

/// Projette un nouveau vecteur requête `f32` dans l'espace PCA 3D existant (*out-of-sample*).
pub fn project_out_of_sample_pca(basis: &PcaBasis3d, query: &[f32]) -> [f64; 3] {
    if basis.dimensions == 0
        || query.len() != basis.dimensions
        || basis.mean.len() != basis.dimensions
    {
        return [0.0, 0.0, 0.0];
    }
    let normalized;
    let src: &[f32] = if basis.normalize_l2 {
        normalized = l2_normalize_f32(query);
        &normalized
    } else {
        query
    };

    let mut out = [0.0_f64; 3];
    for (axis_idx, comp) in basis.components.iter().enumerate() {
        if comp.len() != basis.dimensions {
            continue;
        }
        let dot: f64 = src
            .iter()
            .zip(basis.mean.iter())
            .zip(comp.iter())
            .map(|((&q, &m), &c)| (f64::from(q) - f64::from(m)) * f64::from(c))
            .sum();
        if let Some(slot) = out.get_mut(axis_idx) {
            *slot = sanitize_f64(dot);
        }
    }
    out
}

/// Normalise des coordonnées 3D dans un cube centré `[-1.0, 1.0]` avec facteur d'échelle isotrope.
pub fn normalize_coords_isotropic_3d(coords: &[[f64; 3]]) -> Vec<[f64; 3]> {
    if coords.is_empty() {
        return Vec::new();
    }
    let mut sum = [0.0_f64; 3];
    for p in coords {
        sum[0] += p[0];
        sum[1] += p[1];
        sum[2] += p[2];
    }
    let inv = 1.0 / (coords.len() as f64);
    let cx = sum[0] * inv;
    let cy = sum[1] * inv;
    let cz = sum[2] * inv;

    let mut max_span = 0.0_f64;
    for p in coords {
        max_span = max_span
            .max((p[0] - cx).abs())
            .max((p[1] - cy).abs())
            .max((p[2] - cz).abs());
    }
    let scale = if max_span > ZERO_NORM_EPS {
        1.0 / max_span
    } else {
        1.0
    };
    coords
        .iter()
        .map(|p| {
            [
                round_4((p[0] - cx) * scale),
                round_4((p[1] - cy) * scale),
                round_4((p[2] - cz) * scale),
            ]
        })
        .collect()
}

fn empty_spectral_result(n: usize, dim: usize) -> SpectralPcaResult {
    SpectralPcaResult {
        coords_3d: vec![[0.0, 0.0, 0.0]; n],
        basis: PcaBasis3d {
            dimensions: dim,
            normalize_l2: true,
            mean: vec![0.0; dim],
            components: [vec![0.0; dim], vec![0.0; dim], vec![0.0; dim]],
            explained_variance: [0.0, 0.0, 0.0],
        },
        subspace_z: Vec::new(),
        subspace_dim: 0,
    }
}

fn compute_mean_quantized(vecs: &QuantizedUnitVectors) -> Vec<f64> {
    let dim = vecs.dim();
    let n = vecs.len();
    let mut mean = vec![0.0_f64; dim];
    for idx in 0..n {
        let Some(row) = vecs.row_i8(idx) else {
            continue;
        };
        let scale = f64::from(vecs.scale(idx));
        if scale == 0.0 {
            continue;
        }
        for (m, &q) in mean.iter_mut().zip(row.iter()) {
            *m += f64::from(q) * scale;
        }
    }
    let inv_n = 1.0 / (n.max(1) as f64);
    for m in &mut mean {
        *m *= inv_n;
    }
    mean
}

fn compute_total_variance_quantized(vecs: &QuantizedUnitVectors, mean: &[f64]) -> f64 {
    let mut total = 0.0_f64;
    for idx in 0..vecs.len() {
        let Some(row) = vecs.row_i8(idx) else {
            continue;
        };
        let scale = f64::from(vecs.scale(idx));
        for (&q, &m) in row.iter().zip(mean.iter()) {
            let c = f64::from(q) * scale - m;
            total += c * c;
        }
    }
    total
}

fn fit_exact_3d(
    vecs: &QuantizedUnitVectors,
    mean: &[f64],
    total_variance: f64,
) -> SpectralPcaResult {
    let n = vecs.len();
    let dim = vecs.dim();
    let mut centered = vec![0.0_f32; n.saturating_mul(dim)];
    for (idx, dst_row) in centered.chunks_exact_mut(dim).enumerate() {
        if let Some(src_row) = vecs.row_i8(idx) {
            let scale = f64::from(vecs.scale(idx));
            for ((dst, &q), &m) in dst_row.iter_mut().zip(src_row.iter()).zip(mean.iter()) {
                *dst = (f64::from(q) * scale - m) as f32;
            }
        }
    }

    let (mut axes, lambdas) = extract_top_3_axes(&centered, n, dim, total_variance);
    for ax in &mut axes {
        canonicalize_sign(ax);
    }

    let mut coords_3d = Vec::with_capacity(n);
    for row in centered.chunks_exact(dim) {
        let x = sanitize_f64(dot_f32_f64(row, &axes[0]));
        let y = sanitize_f64(dot_f32_f64(row, &axes[1]));
        let z = sanitize_f64(dot_f32_f64(row, &axes[2]));
        coords_3d.push([x, y, z]);
    }

    let ev = compute_explained_3(&lambdas, total_variance);
    let mean_f32: Vec<f32> = mean.iter().map(|&v| v as f32).collect();
    let comp_f32 = [
        axes[0].iter().map(|&v| v as f32).collect(),
        axes[1].iter().map(|&v| v as f32).collect(),
        axes[2].iter().map(|&v| v as f32).collect(),
    ];

    let (subspace_z, subspace_dim) = if dim <= 64 {
        (centered, dim)
    } else {
        (Vec::new(), 0)
    };

    SpectralPcaResult {
        coords_3d,
        basis: PcaBasis3d {
            dimensions: dim,
            normalize_l2: true,
            mean: mean_f32,
            components: comp_f32,
            explained_variance: ev,
        },
        subspace_z,
        subspace_dim,
    }
}

fn fit_randomized_subspace_3d(
    vecs: &QuantizedUnitVectors,
    mean: &[f64],
    total_variance: f64,
    r: usize,
) -> SpectralPcaResult {
    let n = vecs.len();
    let dim = vecs.dim();
    let omega = deterministic_rademacher_matrix(dim, r);

    // Passe 1 : M = C^T (C * Omega), matrice compacte dim × r (ex. 4096 × 48 = 768 Ko).
    let mut m_mat = vec![0.0_f64; dim.saturating_mul(r)];
    let mut row_buf = vec![0.0_f32; dim];
    let mut y_buf = vec![0.0_f64; r];

    for idx in 0..n {
        fill_centered_row(vecs, idx, mean, &mut row_buf);
        y_buf.fill(0.0);
        for (&c_ij, omega_row) in row_buf.iter().zip(omega.chunks_exact(r)) {
            let cf = f64::from(c_ij);
            if cf == 0.0 {
                continue;
            }
            for (y_k, &w_jk) in y_buf.iter_mut().zip(omega_row.iter()) {
                *y_k += cf * f64::from(w_jk);
            }
        }
        for (&c_ij, m_row) in row_buf.iter().zip(m_mat.chunks_exact_mut(r)) {
            let cf = f64::from(c_ij);
            if cf == 0.0 {
                continue;
            }
            for (m_jk, &y_k) in m_row.iter_mut().zip(y_buf.iter()) {
                *m_jk += cf * y_k;
            }
        }
    }

    // Orthonormalisation QR modifiée sur les r colonnes de M -> Q (stocké en colonnes r × dim).
    let q_cols = modified_gram_schmidt_columns(&m_mat, dim, r);
    let actual_r = q_cols.len();
    if actual_r == 0 {
        return empty_spectral_result(n, dim);
    }

    // Passe 2 : projection Z = C * Q (N × actual_r en f32).
    let mut z_mat = vec![0.0_f32; n.saturating_mul(actual_r)];
    for (idx, z_row) in z_mat.chunks_exact_mut(actual_r).enumerate() {
        fill_centered_row(vecs, idx, mean, &mut row_buf);
        for (z_k, q_col) in z_row.iter_mut().zip(q_cols.iter()) {
            *z_k = dot_f32_f64(&row_buf, q_col) as f32;
        }
    }

    // PCA exacte sur Z (matrice N × actual_r, minuscule).
    let (u_axes, lambdas) = extract_top_3_axes(&z_mat, n, actual_r, total_variance);

    // Relèvement des axes propres v_k = Q * u_k dans R^dim et signe canonique.
    let mut lifted = [vec![0.0_f64; dim], vec![0.0_f64; dim], vec![0.0_f64; dim]];
    let mut signs = [1.0_f64; 3];
    for (axis_idx, (u_vec, dst_v)) in u_axes.iter().zip(lifted.iter_mut()).enumerate() {
        for (&u_k, q_col) in u_vec.iter().zip(q_cols.iter()) {
            for (dst, &q_val) in dst_v.iter_mut().zip(q_col.iter()) {
                *dst += u_k * q_val;
            }
        }
        let flipped = canonicalize_sign(dst_v);
        if flipped {
            if let Some(s) = signs.get_mut(axis_idx) {
                *s = -1.0;
            }
        }
    }

    let mut coords_3d = Vec::with_capacity(n);
    for z_row in z_mat.chunks_exact(actual_r) {
        let x = sanitize_f64(dot_f32_f64(z_row, &u_axes[0]) * signs[0]);
        let y = sanitize_f64(dot_f32_f64(z_row, &u_axes[1]) * signs[1]);
        let z = sanitize_f64(dot_f32_f64(z_row, &u_axes[2]) * signs[2]);
        coords_3d.push([x, y, z]);
    }

    let ev = compute_explained_3(&lambdas, total_variance);
    let mean_f32: Vec<f32> = mean.iter().map(|&v| v as f32).collect();
    let comp_f32 = [
        lifted[0].iter().map(|&v| v as f32).collect(),
        lifted[1].iter().map(|&v| v as f32).collect(),
        lifted[2].iter().map(|&v| v as f32).collect(),
    ];

    SpectralPcaResult {
        coords_3d,
        basis: PcaBasis3d {
            dimensions: dim,
            normalize_l2: true,
            mean: mean_f32,
            components: comp_f32,
            explained_variance: ev,
        },
        subspace_z: z_mat,
        subspace_dim: actual_r,
    }
}

fn fill_centered_row(vecs: &QuantizedUnitVectors, idx: usize, mean: &[f64], dst: &mut [f32]) {
    if !vecs.decode_into(idx, dst) {
        dst.fill(0.0);
        return;
    }
    for (v, &m) in dst.iter_mut().zip(mean.iter()) {
        *v = (f64::from(*v) - m) as f32;
    }
}

fn deterministic_rademacher_matrix(dim: usize, r: usize) -> Vec<f32> {
    let inv_sqrt_r = 1.0 / (r.max(1) as f32).sqrt();
    let mut mat = Vec::with_capacity(dim.saturating_mul(r));
    let mut state = 0x9E37_79B9_7F4A_7C15_u64 ^ (dim as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    for _ in 0..dim.saturating_mul(r) {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let sign = if (z & 1) == 0 {
            inv_sqrt_r
        } else {
            -inv_sqrt_r
        };
        mat.push(sign);
    }
    mat
}

fn modified_gram_schmidt_columns(mat_row_major: &[f64], rows: usize, cols: usize) -> Vec<Vec<f64>> {
    let mut basis: Vec<Vec<f64>> = Vec::with_capacity(cols);
    for col_idx in 0..cols {
        let mut col = Vec::with_capacity(rows);
        for row in mat_row_major.chunks_exact(cols) {
            col.push(row.get(col_idx).copied().unwrap_or(0.0));
        }
        // Deux passes de ré-orthogonalisation (stabilisation numérique).
        for _ in 0..2 {
            for prev in &basis {
                orthogonalize_against(&mut col, prev);
            }
        }
        if normalize_in_place(&mut col) {
            basis.push(col);
        }
    }
    basis
}

fn extract_top_3_axes(
    centered: &[f32],
    n: usize,
    dim: usize,
    total_variance: f64,
) -> ([Vec<f64>; 3], [f64; 3]) {
    let (v1, l1) = power_iterate(centered, n, dim, &[]);
    let mut prev = vec![v1.clone()];

    let (v2, l2) = if dim > 1 && total_variance > l1 + ZERO_NORM_EPS {
        let (vec2, eig2) = power_iterate(centered, n, dim, &prev);
        prev.push(vec2.clone());
        (vec2, eig2)
    } else {
        (vec![0.0_f64; dim], 0.0_f64)
    };

    let (v3, l3) = if dim > 2 && total_variance > l1 + l2 + ZERO_NORM_EPS {
        power_iterate(centered, n, dim, &prev)
    } else {
        (vec![0.0_f64; dim], 0.0_f64)
    };

    ([v1, v2, v3], [l1, l2, l3])
}

fn compute_explained_3(lambdas: &[f64; 3], total_variance: f64) -> [f64; 3] {
    if total_variance <= ZERO_NORM_EPS {
        return [0.0, 0.0, 0.0];
    }
    let var1 = (lambdas[0] / total_variance).clamp(0.0, 1.0);
    let var2 = (lambdas[1] / total_variance).clamp(0.0, (1.0 - var1).max(0.0));
    let var3 = (lambdas[2] / total_variance).clamp(0.0, (1.0 - var1 - var2).max(0.0));
    [round_4(var1), round_4(var2), round_4(var3)]
}

/// Itération de la puissance sur `CᵀC` sans matérialiser `D×D`.
fn power_iterate(
    centered: &[f32],
    n: usize,
    dim: usize,
    deflate_dirs: &[Vec<f64>],
) -> (Vec<f64>, f64) {
    let mut v = initial_guess(centered, dim, deflate_dirs);
    if !normalize_in_place(&mut v) {
        return (vec![0.0_f64; dim], 0.0);
    }

    let mut u = vec![0.0_f64; n];
    let mut w = vec![0.0_f64; dim];

    for _ in 0..MAX_POWER_ITERATIONS {
        for (u_i, row) in u.iter_mut().zip(centered.chunks_exact(dim)) {
            *u_i = dot_f32_f64(row, &v);
        }

        w.fill(0.0);
        for (&u_i, row) in u.iter().zip(centered.chunks_exact(dim)) {
            if u_i == 0.0 {
                continue;
            }
            for (w_j, &c_ij) in w.iter_mut().zip(row.iter()) {
                *w_j += u_i * f64::from(c_ij);
            }
        }

        for dir in deflate_dirs {
            orthogonalize_against(&mut w, dir);
        }

        if !normalize_in_place(&mut w) {
            return (vec![0.0_f64; dim], 0.0);
        }

        let alignment = dot_f64(&v, &w).abs();
        std::mem::swap(&mut v, &mut w);
        if 1.0 - alignment < CONVERGENCE_TOL {
            break;
        }
    }

    for dir in deflate_dirs {
        orthogonalize_against(&mut v, dir);
    }
    if !normalize_in_place(&mut v) {
        return (vec![0.0_f64; dim], 0.0);
    }

    let mut eig = 0.0_f64;
    for row in centered.chunks_exact(dim) {
        let proj = dot_f32_f64(row, &v);
        eig += proj * proj;
    }

    if eig <= ZERO_NORM_EPS || !eig.is_finite() {
        (vec![0.0_f64; dim], 0.0)
    } else {
        (v, eig)
    }
}

fn initial_guess(centered: &[f32], dim: usize, deflate_dirs: &[Vec<f64>]) -> Vec<f64> {
    let mut best_row: Option<&[f32]> = None;
    let mut best_norm_sq = 0.0_f64;

    for row in centered.chunks_exact(dim) {
        let mut norm_sq = 0.0_f64;
        for &c in row {
            let v = f64::from(c);
            norm_sq += v * v;
        }
        for dir in deflate_dirs {
            let proj = dot_f32_f64(row, dir);
            norm_sq = (norm_sq - proj * proj).max(0.0);
        }
        if norm_sq > best_norm_sq {
            best_norm_sq = norm_sq;
            best_row = Some(row);
        }
    }

    let mut v = vec![0.0_f64; dim];
    if let Some(row) = best_row {
        if best_norm_sq > ZERO_NORM_EPS {
            for (idx, (dst, &src)) in v.iter_mut().zip(row.iter()).enumerate() {
                let eps = 1e-6 * (((idx % 7) as f64) - 3.0);
                *dst = f64::from(src) + eps;
            }
            for dir in deflate_dirs {
                orthogonalize_against(&mut v, dir);
            }
            if l2_norm(&v) > ZERO_NORM_EPS {
                return v;
            }
        }
    }

    let phase = 1.373 + (deflate_dirs.len() as f64) * 0.944;
    for (idx, dst) in v.iter_mut().enumerate() {
        *dst = ((idx as f64 + 1.0) * phase).sin() + 0.25;
    }
    for dir in deflate_dirs {
        orthogonalize_against(&mut v, dir);
    }
    v
}

/// Rend l'orientation d'un axe strictement déterministe (retourne `true` si inversé).
fn canonicalize_sign(vec: &mut [f64]) -> bool {
    let mut max_abs = 0.0_f64;
    let mut max_val = 0.0_f64;
    for &v in vec.iter() {
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
            max_val = v;
        }
    }
    if max_val < 0.0 {
        for v in vec.iter_mut() {
            *v = -*v;
        }
        return true;
    }
    false
}

fn orthogonalize_against(v: &mut [f64], basis: &[f64]) {
    let proj = dot_f64(v, basis);
    for (x, &b) in v.iter_mut().zip(basis.iter()) {
        *x -= proj * b;
    }
}

fn dot_f32_f64(a: &[f32], b: &[f64]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| f64::from(x) * y)
        .sum()
}

fn dot_f64(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

fn l2_norm(v: &[f64]) -> f64 {
    dot_f64(v, v).sqrt()
}

fn normalize_in_place(v: &mut [f64]) -> bool {
    let n = l2_norm(v);
    if !n.is_finite() || n <= ZERO_NORM_EPS {
        return false;
    }
    let inv = 1.0 / n;
    for x in v.iter_mut() {
        *x *= inv;
    }
    true
}

fn sanitize_f64(v: f64) -> f64 {
    if v.is_finite() {
        round_4(v)
    } else {
        0.0
    }
}

fn round_4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::{
        fit_spectral_manifold_pca, l2_normalize_f32, project_out_of_sample_pca, project_pca_2d,
        QuantizedUnitVectors,
    };

    #[test]
    fn pca_separates_orthogonal_axes_and_is_deterministic() {
        let pts = vec![
            vec![10.0, 0.1, 3.0, 0.0],
            vec![10.0, -0.1, -3.0, 0.0],
            vec![-10.0, 0.1, 3.0, 0.0],
            vec![-10.0, -0.1, -3.0, 0.0],
        ];
        let r1 = project_pca_2d(&pts);
        let r2 = project_pca_2d(&pts);
        assert_eq!(
            r1, r2,
            "la projection PCA doit être strictement déterministe"
        );
        assert_eq!(r1.coords.len(), 4);
        assert!(r1.explained_variance[0] > 0.90);
        assert!(r1.explained_variance[1] > 0.07);
        assert!(r1.explained_variance[0] + r1.explained_variance[1] <= 1.0001);
        assert!(r1.coords[0][0] > 9.5);
        assert!(r1.coords[2][0] < -9.5);
        assert!(r1.coords[0][1] > 2.5);
        assert!(r1.coords[1][1] < -2.5);
    }

    #[test]
    fn pca_handles_degenerate_and_empty_inputs() {
        assert!(project_pca_2d(&[]).coords.is_empty());

        let single = project_pca_2d(&[vec![1.0, 2.0, 3.0]]);
        assert_eq!(single.coords, vec![[0.0, 0.0]]);
        assert_eq!(single.explained_variance, [0.0, 0.0]);

        let identical = project_pca_2d(&[vec![5.0, 5.0], vec![5.0, 5.0], vec![5.0, 5.0]]);
        assert_eq!(identical.coords, vec![[0.0, 0.0]; 3]);
        assert_eq!(identical.explained_variance, [0.0, 0.0]);

        let line = project_pca_2d(&[
            vec![0.0, 0.0, 0.0],
            vec![2.0, 0.0, 0.0],
            vec![4.0, 0.0, 0.0],
        ]);
        assert!(line.explained_variance[0] > 0.99);
        assert_eq!(line.explained_variance[1], 0.0);
    }

    #[test]
    fn quantized_unit_vectors_preserve_cosine_and_out_of_sample_pca() {
        let mut raw = Vec::new();
        for i in 0..80 {
            let mut v = vec![0.0_f32; 160];
            let cluster = i % 3;
            v[cluster * 20] = 5.0 + (i as f32) * 0.02;
            v[cluster * 20 + 1] = ((i / 3) as f32) * 0.1;
            v[100 + (i % 10)] = 0.5;
            raw.push(v);
        }
        let qv = QuantizedUnitVectors::from_f32_rows(&raw);
        assert_eq!(qv.len(), 80);
        assert!((qv.cosine(0, 0) - 1.0).abs() < 0.02);
        assert!(qv.cosine(0, 3) > 0.90);
        assert!(qv.cosine(0, 1) < 0.30);

        let res = fit_spectral_manifold_pca(&qv, 32);
        assert_eq!(res.coords_3d.len(), 80);
        assert!(res.basis.explained_variance[0] > 0.25);

        let q0_norm = l2_normalize_f32(&raw[0]);
        let proj = project_out_of_sample_pca(&res.basis, &q0_norm);
        let dx = (proj[0] - res.coords_3d[0][0]).abs();
        let dy = (proj[1] - res.coords_3d[0][1]).abs();
        let dz = (proj[2] - res.coords_3d[0][2]).abs();
        assert!(
            dx < 0.03 && dy < 0.03 && dz < 0.03,
            "dx={dx} dy={dy} dz={dz}"
        );
    }

    #[test]
    fn randomized_subspace_handles_large_matrix_deterministically() {
        // Force le chemin randomized subspace (> 28 Mo centrés) : 2200 × 3200 (>28 Mo) -> test rapide
        // ou dim=4096 × 1800 = 29.4 Mo.
        let n = 1800;
        let dim = 4096;
        let mut qv = QuantizedUnitVectors::new(dim, n);
        let mut row = vec![0.0_f32; dim];
        for i in 0..n {
            row.fill(0.0);
            let c = i % 3;
            row[c * 128] = 6.0;
            row[c * 128 + 1] = ((i % 17) as f32) * 0.15;
            row[512 + (i % 256)] = 0.4;
            qv.push_f32(&row);
        }
        let r1 = fit_spectral_manifold_pca(&qv, 32);
        let r2 = fit_spectral_manifold_pca(&qv, 32);
        assert_eq!(r1.coords_3d.len(), n);
        assert_eq!(r1.coords_3d[0], r2.coords_3d[0]);
        assert_eq!(r1.subspace_dim, 32);
        assert_eq!(r1.subspace_z.len(), n * 32);
        assert!(r1.basis.explained_variance[0] > 0.20);
    }
}
