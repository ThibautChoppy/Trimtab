//! Projection PCA 2D en Rust pur par itération de la puissance sur `XᵀX` sans matérialisation (V1.3, D015).
//!
//! Propriétés garanties :
//! - Aucune crate d'algèbre lourde, aucun Python, zéro `unsafe`, zéro indexation paniquante ;
//! - Complexité mémoire O(N·D) uniquement (la matrice `D×D` n'est jamais allouée) ;
//! - Signe déterministe par plus grande composante positive pour éviter tout retournement d'axe entre appels.

const MAX_POWER_ITERATIONS: usize = 64;
const CONVERGENCE_TOL: f64 = 1e-10;
const ZERO_NORM_EPS: f64 = 1e-14;

/// Résultat d'une projection PCA 2D.
#[derive(Debug, Clone, PartialEq)]
pub struct Pca2dResult {
    pub coords: Vec<[f64; 2]>,
    pub explained_variance: [f64; 2],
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

    // 1. Calcul de la moyenne colonne par colonne (accumulation f64).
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

    // 2. Matrice centrée stockée à plat en f32 (empreinte RAM minimale D015) + trace totale.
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

    // 3. PC1 par itération de la puissance matrix-free : w = Xᵀ(X v).
    let (v1, lambda1) = power_iterate(&centered, n, dim, None);
    let mut v1 = v1;
    canonicalize_sign(&mut v1);

    // 4. PC2 par itération de la puissance déflatée (orthogonale à PC1).
    let (v2, lambda2) = if dim > 1 && total_variance > lambda1 + ZERO_NORM_EPS {
        let (mut vec2, eig2) = power_iterate(&centered, n, dim, Some(&v1));
        canonicalize_sign(&mut vec2);
        (vec2, eig2)
    } else {
        (vec![0.0_f64; dim], 0.0_f64)
    };

    // 5. Projection des N points centrés sur (v1, v2).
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

/// Itération de la puissance sur `CᵀC` sans jamais matérialiser la matrice `D×D`.
/// Si `deflate_dir` est fourni, chaque étape projette dans le sous-espace orthogonal à `deflate_dir`.
fn power_iterate(
    centered: &[f32],
    n: usize,
    dim: usize,
    deflate_dir: Option<&[f64]>,
) -> (Vec<f64>, f64) {
    let mut v = initial_guess(centered, dim, deflate_dir);
    if !normalize_in_place(&mut v) {
        return (vec![0.0_f64; dim], 0.0);
    }

    let mut u = vec![0.0_f64; n];
    let mut w = vec![0.0_f64; dim];

    for _ in 0..MAX_POWER_ITERATIONS {
        // u = C * v
        for (u_i, row) in u.iter_mut().zip(centered.chunks_exact(dim)) {
            *u_i = dot_f32_f64(row, &v);
        }

        // w = Cᵀ * u
        w.fill(0.0);
        for (&u_i, row) in u.iter().zip(centered.chunks_exact(dim)) {
            if u_i == 0.0 {
                continue;
            }
            for (w_j, &c_ij) in w.iter_mut().zip(row.iter()) {
                *w_j += u_i * f64::from(c_ij);
            }
        }

        if let Some(d1) = deflate_dir {
            orthogonalize_against(&mut w, d1);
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

    if let Some(d1) = deflate_dir {
        orthogonalize_against(&mut v, d1);
        if !normalize_in_place(&mut v) {
            return (vec![0.0_f64; dim], 0.0);
        }
    }

    // Valeur propre exacte : λ = ||C v||₂² = vᵀ Cᵀ C v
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

/// Construit un vecteur initial déterministe à forte énergie (ligne centrée de plus grande norme
/// résiduelle, avec repli trigonométrique déterministe).
fn initial_guess(centered: &[f32], dim: usize, deflate_dir: Option<&[f64]>) -> Vec<f64> {
    let mut best_row: Option<&[f32]> = None;
    let mut best_norm_sq = 0.0_f64;

    for row in centered.chunks_exact(dim) {
        let mut norm_sq = 0.0_f64;
        for &c in row {
            let v = f64::from(c);
            norm_sq += v * v;
        }
        if let Some(d1) = deflate_dir {
            let proj = dot_f32_f64(row, d1);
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
                // Infime perturbation déterministe pour rompre toute symétrie exacte.
                let eps = 1e-6 * (((idx % 7) as f64) - 3.0);
                *dst = f64::from(src) + eps;
            }
            if let Some(d1) = deflate_dir {
                orthogonalize_against(&mut v, d1);
            }
            if l2_norm(&v) > ZERO_NORM_EPS {
                return v;
            }
        }
    }

    // Repli déterministe si les lignes étaient presque colinéaires.
    let phase = if deflate_dir.is_some() { 2.317 } else { 1.373 };
    for (idx, dst) in v.iter_mut().enumerate() {
        *dst = ((idx as f64 + 1.0) * phase).sin() + 0.25;
    }
    if let Some(d1) = deflate_dir {
        orthogonalize_against(&mut v, d1);
    }
    v
}

/// Rend l'orientation d'un axe strictement déterministe : la composante de plus grande magnitude
/// (en cas d'égalité, l'indice le plus petit) est forcée positive.
fn canonicalize_sign(vec: &mut [f64]) {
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
    }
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
    use super::project_pca_2d;

    #[test]
    fn pca_separates_orthogonal_axes_and_is_deterministic() {
        // Variance dominante sur axe 0 (amplitude ~10), secondaire sur axe 2 (amplitude ~3), bruit minime sur axe 1.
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

        // Variance expliquée : PC1 = 100 / 109.01 (~0.9173), PC2 = 9 / 109.01 (~0.0826)
        assert!(r1.explained_variance[0] > 0.90);
        assert!(r1.explained_variance[1] > 0.07);
        assert!(r1.explained_variance[0] + r1.explained_variance[1] <= 1.0001);

        // Signe canonique : x0 > 0 pour le point (+10, ...) et x2 < 0 pour (-10, ...)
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

        // Points colinéaires (rang 1) : PC1 = 1.0, PC2 = 0.0
        let line = project_pca_2d(&[
            vec![0.0, 0.0, 0.0],
            vec![2.0, 0.0, 0.0],
            vec![4.0, 0.0, 0.0],
        ]);
        assert!(line.explained_variance[0] > 0.99);
        assert_eq!(line.explained_variance[1], 0.0);
    }
}
