//! Backend optionnel d'embeddings ONNX embarqué (`--features onnx-embed`, hors image par défaut — D006 & D014).
//! 100 % Rust pur via `tract-onnx` : aucune dépendance C++/CUDA, sobre en RAM pour matériel contraint (D015).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tract_onnx::prelude::*;

use crate::inference::InferenceError;
use crate::pack::inference::ResolvedModelProfile;

const MAX_SEQ_LEN: usize = 256;

/// Génère les vecteurs d'embeddings localement via un modèle ONNX (`model.onnx` dans `model_dir`).
pub fn embed_with_onnx(
    profile: &ResolvedModelProfile,
    texts: &[String],
) -> Result<Vec<Vec<f32>>, InferenceError> {
    let model_dir_str = profile
        .model_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            InferenceError::InvalidConfig(
                "champ 'model_dir' requis pour le protocole onnx_embedded".to_string(),
            )
        })?;

    let model_dir = PathBuf::from(model_dir_str);
    let model_path = resolve_model_file(&model_dir)?;
    let tokenizer = SimpleWordPieceTokenizer::load_optional(&model_dir);

    let batch_size = texts.len();
    let encoded: Vec<Vec<i64>> = texts
        .iter()
        .map(|t| tokenizer.encode(t, MAX_SEQ_LEN))
        .collect();
    let seq_len = encoded
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_SEQ_LEN);

    let mut input_ids = vec![0_i64; batch_size * seq_len];
    let mut attention_mask = vec![0_i64; batch_size * seq_len];
    for (row, tokens) in encoded.iter().enumerate() {
        for (col, tok_id) in tokens.iter().take(seq_len).enumerate() {
            if let Some(slot) = input_ids.get_mut(row * seq_len + col) {
                *slot = *tok_id;
            }
            if let Some(mask_slot) = attention_mask.get_mut(row * seq_len + col) {
                *mask_slot = 1;
            }
        }
    }

    let mut raw_model = tract_onnx::onnx()
        .model_for_path(&model_path)
        .map_err(|e| InferenceError::InvalidConfig(format!("échec chargement ONNX : {e}")))?;

    let input_count = raw_model
        .input_outlets()
        .map_err(|e| InferenceError::InvalidConfig(format!("entrées ONNX invalides : {e}")))?
        .len();
    if input_count == 0 {
        return Err(InferenceError::InvalidConfig(
            "le modèle ONNX ne déclare aucune entrée".to_string(),
        ));
    }

    for idx in 0..input_count {
        raw_model
            .set_input_fact(idx, i64::fact([batch_size, seq_len]).into())
            .map_err(|e| {
                InferenceError::InvalidConfig(format!(
                    "impossible de typer l'entrée ONNX #{idx} : {e}"
                ))
            })?;
    }

    let runnable = raw_model
        .into_optimized()
        .and_then(|m| m.into_runnable())
        .map_err(|e| InferenceError::InvalidConfig(format!("optimisation ONNX échouée : {e}")))?;

    let ids_tensor: Tensor =
        tract_ndarray::Array2::from_shape_vec((batch_size, seq_len), input_ids)
            .map_err(|e| InferenceError::InvalidResponse(e.to_string()))?
            .into();
    let mask_tensor: Tensor =
        tract_ndarray::Array2::from_shape_vec((batch_size, seq_len), attention_mask.clone())
            .map_err(|e| InferenceError::InvalidResponse(e.to_string()))?
            .into();
    let type_ids_tensor: Tensor = tract_ndarray::Array2::<i64>::zeros((batch_size, seq_len)).into();

    let mut inputs: TVec<TValue> = tvec![ids_tensor.into()];
    if input_count >= 2 {
        inputs.push(mask_tensor.into());
    }
    if input_count >= 3 {
        inputs.push(type_ids_tensor.into());
    }

    let outputs = runnable
        .run(inputs)
        .map_err(|e| InferenceError::InvalidResponse(format!("exécution ONNX échouée : {e}")))?;
    let first_output = outputs
        .first()
        .ok_or_else(|| InferenceError::InvalidResponse("sortie ONNX vide".to_string()))?;

    extract_and_normalize_vectors(first_output, batch_size, seq_len, &attention_mask)
}

fn resolve_model_file(dir: &Path) -> Result<PathBuf, InferenceError> {
    if dir.is_file() {
        return Ok(dir.to_path_buf());
    }
    let candidate = dir.join("model.onnx");
    if candidate.is_file() {
        return Ok(candidate);
    }
    Err(InferenceError::InvalidConfig(format!(
        "fichier 'model.onnx' introuvable dans '{}'",
        dir.display()
    )))
}

fn extract_and_normalize_vectors(
    output: &TValue,
    batch_size: usize,
    seq_len: usize,
    attention_mask: &[i64],
) -> Result<Vec<Vec<f32>>, InferenceError> {
    let shape = output.shape();
    let view = output.try_as_plain_ram().map_err(|e| {
        InferenceError::InvalidResponse(format!("tenseur en mémoire attendu : {e}"))
    })?;
    let data = view
        .as_slice::<f32>()
        .map_err(|e| InferenceError::InvalidResponse(format!("tenseur f32 attendu : {e}")))?;

    match shape {
        [b, dim] if *b == batch_size && *dim > 0 => {
            let mut result = Vec::with_capacity(batch_size);
            for row in 0..batch_size {
                let start = row * *dim;
                let end = start + *dim;
                let slice = data.get(start..end).ok_or_else(|| {
                    InferenceError::InvalidResponse("tranche 2D ONNX hors bornes".to_string())
                })?;
                result.push(l2_normalize(slice));
            }
            Ok(result)
        }
        [b, s, dim] if *b == batch_size && *s == seq_len && *dim > 0 => {
            let mut result = Vec::with_capacity(batch_size);
            for row in 0..batch_size {
                let mut accum = vec![0.0_f32; *dim];
                let mut valid_tokens = 0.0_f32;
                for tok in 0..seq_len {
                    let is_active = attention_mask
                        .get(row * seq_len + tok)
                        .copied()
                        .unwrap_or(0)
                        > 0;
                    if !is_active {
                        continue;
                    }
                    valid_tokens += 1.0;
                    let offset = (row * seq_len + tok) * *dim;
                    if let Some(slice) = data.get(offset..offset + *dim) {
                        for (acc, val) in accum.iter_mut().zip(slice.iter()) {
                            *acc += *val;
                        }
                    }
                }
                let denom = valid_tokens.max(1.0);
                for acc in &mut accum {
                    *acc /= denom;
                }
                result.push(l2_normalize(&accum));
            }
            Ok(result)
        }
        other => Err(InferenceError::InvalidResponse(format!(
            "forme de sortie ONNX non supportée : {other:?} (attendu [B, D] ou [B, S, D])"
        ))),
    }
}

pub(crate) fn l2_normalize(values: &[f32]) -> Vec<f32> {
    let norm_sq: f32 = values.iter().map(|v| v * v).sum();
    let norm = norm_sq.sqrt();
    if norm <= f32::EPSILON {
        return values.to_vec();
    }
    values.iter().map(|v| v / norm).collect()
}

/// Tokenizer WordPiece léger 100 % Rust (supporte `vocab.txt`, `tokenizer.json` ou repli hachage).
pub(crate) struct SimpleWordPieceTokenizer {
    vocab: HashMap<String, i64>,
    cls_id: i64,
    sep_id: i64,
    unk_id: i64,
}

impl SimpleWordPieceTokenizer {
    pub(crate) fn load_optional(model_dir: &Path) -> Self {
        let mut vocab = HashMap::new();
        let vocab_txt = model_dir.join("vocab.txt");
        if let Ok(content) = std::fs::read_to_string(&vocab_txt) {
            for (idx, line) in content.lines().enumerate() {
                let tok = line.trim();
                if !tok.is_empty() {
                    vocab.insert(tok.to_string(), idx as i64);
                }
            }
        } else if let Ok(raw_json) = std::fs::read_to_string(model_dir.join("tokenizer.json")) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw_json) {
                if let Some(map) = parsed
                    .get("model")
                    .and_then(|m| m.get("vocab"))
                    .and_then(Value::as_object)
                {
                    for (tok, id_val) in map {
                        if let Some(id) = id_val.as_i64() {
                            vocab.insert(tok.clone(), id);
                        }
                    }
                }
            }
        }

        let cls_id = vocab.get("[CLS]").copied().unwrap_or(101);
        let sep_id = vocab.get("[SEP]").copied().unwrap_or(102);
        let unk_id = vocab.get("[UNK]").copied().unwrap_or(100);
        Self {
            vocab,
            cls_id,
            sep_id,
            unk_id,
        }
    }

    pub(crate) fn encode(&self, text: &str, max_len: usize) -> Vec<i64> {
        let cap = max_len.max(2);
        let mut ids = Vec::with_capacity(cap.min(64));
        ids.push(self.cls_id);

        for raw_word in text.split_whitespace() {
            if ids.len() + 1 >= cap {
                break;
            }
            let lower = raw_word.to_ascii_lowercase();
            let clean = lower.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
            if clean.is_empty() {
                continue;
            }
            if self.vocab.is_empty() {
                // Repli déterministe si aucun fichier de vocabulaire n'est présent.
                let mut hash: u32 = 2_166_136_261;
                for b in clean.as_bytes() {
                    hash ^= u32::from(*b);
                    hash = hash.wrapping_mul(16_777_619);
                }
                ids.push(i64::from((hash % 30_000) + 1));
            } else if let Some(id) = self.vocab.get(clean) {
                ids.push(*id);
            } else {
                ids.push(self.unk_id);
            }
        }

        ids.push(self.sep_id);
        ids
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use tract_onnx::prelude::{tract_ndarray, TValue, Tensor};

    use super::{extract_and_normalize_vectors, l2_normalize, SimpleWordPieceTokenizer};

    fn close(actual: &[f32], expected: &[f32]) -> bool {
        actual.len() == expected.len()
            && actual
                .iter()
                .zip(expected)
                .all(|(a, e)| (a - e).abs() < 1e-5)
    }

    #[test]
    fn reads_sentence_and_token_level_outputs() {
        // Sortie [B, D] : un vecteur par texte, seulement normalisé.
        let sentences: Tensor = tract_ndarray::arr2(&[[3.0_f32, 4.0], [0.0, 2.0]]).into();
        let sentences: TValue = sentences.into();
        let vectors = extract_and_normalize_vectors(&sentences, 2, 3, &[1; 6]).expect("[B, D]");
        assert!(close(&vectors[0], &[0.6, 0.8]));
        assert!(close(&vectors[1], &[0.0, 1.0]));

        // Sortie [B, S, D] : moyenne des seuls jetons actifs du masque, puis normalisation.
        let tokens: Tensor =
            tract_ndarray::arr3(&[[[2.0_f32, 0.0], [0.0, 2.0], [50.0, 50.0]]]).into();
        let tokens: TValue = tokens.into();
        let pooled = extract_and_normalize_vectors(&tokens, 1, 3, &[1, 1, 0]).expect("[B, S, D]");
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert!(close(&pooled[0], &[half, half]));

        // Type ou forme inattendus : une erreur, jamais un vecteur faux.
        let integers: Tensor = tract_ndarray::arr2(&[[1_i64, 2]]).into();
        let integers: TValue = integers.into();
        assert!(extract_and_normalize_vectors(&integers, 1, 2, &[1, 1]).is_err());
        assert!(extract_and_normalize_vectors(&sentences, 5, 3, &[1; 15]).is_err());
    }

    #[test]
    fn normalizes_vectors_and_tokenizes_vocab_txt() {
        let norm = l2_normalize(&[3.0, 4.0]);
        assert!((norm.first().copied().unwrap_or(0.0) - 0.6).abs() < 1e-5);
        assert!((norm.get(1).copied().unwrap_or(0.0) - 0.8).abs() < 1e-5);

        let dir = tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("vocab.txt"),
            "[PAD]\n[UNK]\n[CLS]\n[SEP]\ntrimtab\nrust\n",
        )
        .expect("write vocab");
        let tok = SimpleWordPieceTokenizer::load_optional(dir.path());
        let ids = tok.encode("Trimtab Rust!", 16);
        assert_eq!(ids, vec![2, 4, 5, 3]);
    }
}
