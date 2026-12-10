//! Filtre obligatoire anti-fuite de secrets et troncature bornée UTF-8 (EROM / D010 / D015).
//!
//! Appliqué systématiquement sur `stdout`, `stderr` et les détails d'audit AVANT persistance
//! SQLite et AVANT retour MCP/REST. Zéro dépendance regex lourde, zéro `unsafe`, zéro indexation paniquante.

pub const REDACTED_MARKER: &str = "[REDACTED]";

const PEM_BEGIN_PREFIX: &str = "-----BEGIN ";
const PEM_PRIVATE_KEY_SUFFIX: &str = "PRIVATE KEY-----";
const PEM_END_PREFIX: &str = "-----END ";

const SECRET_KEY_FRAGMENTS: &[&str] = &[
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "API_KEY",
    "APIKEY",
    "PRIVATE_KEY",
    "ACCESS_KEY",
    "AUTH_KEY",
    "CLIENT_SECRET",
];

/// Masque les secrets connus (clés PEM, Bearer/Basic/JWT, `ghp_`, `github_pat_`, `SCW*`,
/// jetons OpenBao `hvs.`/`hvb.`/`s.`, clés AWS `AKIA*`, `glpat-*`, `sk-*`, et paires
/// `*_SECRET*`/`*_TOKEN*`/`PASSWORD=...`) avant toute persistance ou exposition.
pub fn redact_secrets(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let step1 = redact_pem_blocks(input);
    let step2 = redact_kv_lines(&step1);
    redact_inline_tokens(&step2)
}

/// Tronque une chaîne à au plus `max_bytes` octets sur une frontière UTF-8 valide (sans jamais paniquer).
pub fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_string(), false);
    }
    let suffix = format!("\n...[tronqué à {max_bytes} octets]");
    let budget = max_bytes.saturating_sub(suffix.len());
    let mut end = 0usize;
    for (idx, ch) in input.char_indices() {
        let next = idx.saturating_add(ch.len_utf8());
        if next > budget {
            break;
        }
        end = next;
    }
    let head = input.get(..end).unwrap_or("");
    let mut out = String::with_capacity(head.len().saturating_add(suffix.len()));
    out.push_str(head);
    out.push_str(&suffix);
    (out, true)
}

/// Applique d'abord le masquage de secrets puis la troncature bornée.
pub fn redact_and_truncate(input: &str, max_bytes: usize) -> String {
    let redacted = redact_secrets(input);
    let (bounded, _) = truncate_utf8_bytes(&redacted, max_bytes);
    bounded
}

fn redact_pem_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start_idx) = rest.find(PEM_BEGIN_PREFIX) {
        let before = rest.get(..start_idx).unwrap_or("");
        let after_begin = rest.get(start_idx..).unwrap_or("");
        let header_end_rel = after_begin.find('\n').unwrap_or(after_begin.len());
        let header_line = after_begin
            .get(..header_end_rel)
            .unwrap_or("")
            .trim_end_matches('\r');

        if header_line.ends_with(PEM_PRIVATE_KEY_SUFFIX) {
            out.push_str(before);
            out.push_str(REDACTED_MARKER);
            if let Some(end_rel) = after_begin.find(PEM_END_PREFIX) {
                let tail_from_end = after_begin.get(end_rel..).unwrap_or("");
                let end_line_len = tail_from_end
                    .find('\n')
                    .map(|p| p.saturating_add(1))
                    .unwrap_or(tail_from_end.len());
                let skip = end_rel.saturating_add(end_line_len);
                rest = after_begin.get(skip..).unwrap_or("");
            } else {
                // Bloc PEM tronqué sans balise END : masquer jusqu'à la fin par prudence fail-closed.
                rest = "";
            }
        } else {
            let advance = start_idx.saturating_add(PEM_BEGIN_PREFIX.len());
            out.push_str(rest.get(..advance).unwrap_or(""));
            rest = rest.get(advance..).unwrap_or("");
        }
    }
    out.push_str(rest);
    out
}

fn redact_kv_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for chunk in input.split_inclusive('\n') {
        let (line, nl) = if let Some(stripped) = chunk.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (chunk, "")
        };
        out.push_str(&redact_kv_in_line(line));
        out.push_str(nl);
    }
    out
}

fn redact_kv_in_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        // Cherche le prochain identifiant de clé [A-Za-z0-9_-]+ suivi de '=' ou ':'
        let Some(rest) = line.get(cursor..) else {
            break;
        };
        let Some(sep_rel) = rest.find(['=', ':']) else {
            out.push_str(rest);
            break;
        };
        let sep_idx = cursor.saturating_add(sep_rel);
        let sep_char = rest.as_bytes().get(sep_rel).copied().unwrap_or(b'=');

        // Remonte pour extraire le nom de clé précédant le séparateur (en sautant d'éventuels espaces/guillemets).
        let mut key_end = sep_idx;
        while key_end > cursor {
            let prev = bytes.get(key_end.saturating_sub(1)).copied().unwrap_or(0);
            if prev == b' ' || prev == b'\t' || prev == b'"' || prev == b'\'' {
                key_end = key_end.saturating_sub(1);
            } else {
                break;
            }
        }
        let mut key_start = key_end;
        while key_start > cursor {
            let prev = bytes.get(key_start.saturating_sub(1)).copied().unwrap_or(0);
            if prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'-' {
                key_start = key_start.saturating_sub(1);
            } else {
                break;
            }
        }

        let key = line.get(key_start..key_end).unwrap_or("");
        if is_sensitive_key_name(key) && is_value_following(line, sep_idx, sep_char) {
            // Copie tout jusqu'au séparateur inclus + espaces éventuels
            let mut val_start = sep_idx.saturating_add(1);
            while let Some(&b) = bytes.get(val_start) {
                if b == b' ' || b == b'\t' {
                    val_start = val_start.saturating_add(1);
                } else {
                    break;
                }
            }
            out.push_str(line.get(cursor..val_start).unwrap_or(""));

            // Consomme la valeur (entre guillemets ou jusqu'au prochain délimiteur blanc/virgule/point-virgule/accolade).
            let val_end = find_kv_value_end(bytes, val_start);
            let quote_byte = bytes.get(val_start).copied().unwrap_or(0);
            if (quote_byte == b'"' || quote_byte == b'\'')
                && val_end > val_start.saturating_add(1)
                && bytes.get(val_end.saturating_sub(1)) == Some(&quote_byte)
            {
                out.push(quote_byte as char);
                out.push_str(REDACTED_MARKER);
                out.push(quote_byte as char);
            } else {
                out.push_str(REDACTED_MARKER);
            }
            cursor = val_end;
        } else {
            let next = sep_idx.saturating_add(1);
            out.push_str(line.get(cursor..next).unwrap_or(""));
            cursor = next;
        }
    }

    out
}

fn is_sensitive_key_name(key: &str) -> bool {
    if key.len() < 5 {
        return false;
    }
    let upper = key.to_ascii_uppercase();
    SECRET_KEY_FRAGMENTS.iter().any(|frag| upper.contains(frag))
}

fn is_value_following(line: &str, sep_idx: usize, sep_char: u8) -> bool {
    let after = line.get(sep_idx.saturating_add(1)..).unwrap_or("");
    let trimmed = after.trim_start_matches([' ', '\t']);
    if trimmed.is_empty() {
        return false;
    }
    // Évite les faux positifs sur les URLs (`https://...`) quand le séparateur est `:`
    if sep_char == b':' && trimmed.starts_with("//") {
        return false;
    }
    // Ne remplace pas un objet/tableau JSON ouvrant (`"token": { ... }`)
    !matches!(trimmed.as_bytes().first(), Some(b'{' | b'['))
}

fn find_kv_value_end(bytes: &[u8], start: usize) -> usize {
    let Some(&first) = bytes.get(start) else {
        return start;
    };
    if first == b'"' || first == b'\'' {
        let mut i = start.saturating_add(1);
        while i < bytes.len() {
            let b = bytes.get(i).copied().unwrap_or(0);
            if b == b'\\' {
                i = i.saturating_add(2);
                continue;
            }
            if b == first {
                return i.saturating_add(1);
            }
            i = i.saturating_add(1);
        }
        return bytes.len();
    }
    let mut i = start;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(0);
        if b.is_ascii_whitespace() || matches!(b, b',' | b';' | b'}' | b']' | b')') {
            break;
        }
        i = i.saturating_add(1);
    }
    i
}

fn redact_inline_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;

    while i < bytes.len() {
        let Some(rest) = input.get(i..) else {
            break;
        };

        // 1. Bearer <token> ou Basic <base64> (insensible à la casse, sur frontière de mot)
        if is_word_boundary_before(bytes, i) {
            if let Some(tok_len) = match_auth_scheme(rest, "bearer") {
                out.push_str(rest.get(..6).unwrap_or("Bearer"));
                out.push(' ');
                out.push_str(REDACTED_MARKER);
                i = i.saturating_add(tok_len);
                continue;
            }
            if let Some(tok_len) = match_auth_scheme(rest, "basic") {
                out.push_str(rest.get(..5).unwrap_or("Basic"));
                out.push(' ');
                out.push_str(REDACTED_MARKER);
                i = i.saturating_add(tok_len);
                continue;
            }
        }

        // 2. JWT complet `eyJ... . eyJ... . ...`
        if is_word_boundary_before(bytes, i) && rest.starts_with("eyJ") {
            if let Some(jwt_len) = match_jwt(rest) {
                out.push_str(REDACTED_MARKER);
                i = i.saturating_add(jwt_len);
                continue;
            }
        }

        // 3. Préfixes de jetons connus (GitHub, Scaleway, OpenBao/Vault, AWS, GitLab, OpenAI/Stripe)
        if is_word_boundary_before(bytes, i) {
            if let Some(tok_len) = match_known_token_prefix(rest) {
                out.push_str(REDACTED_MARKER);
                i = i.saturating_add(tok_len);
                continue;
            }
        }

        // Avance d'un caractère UTF-8
        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        i = i.saturating_add(ch.len_utf8());
    }

    out
}

fn is_word_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes.get(idx.saturating_sub(1)).copied().unwrap_or(b' ');
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn match_auth_scheme(rest: &str, scheme: &str) -> Option<usize> {
    let slen = scheme.len();
    let head = rest.get(..slen)?;
    if !head.eq_ignore_ascii_case(scheme) {
        return None;
    }
    let after_scheme = rest.get(slen..)?;
    let ws_len = after_scheme
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    if ws_len == 0 {
        return None;
    }
    let token_part = after_scheme.get(ws_len..)?;
    let tok_len = token_part
        .bytes()
        .take_while(|b| is_token_char(*b) || *b == b'+' || *b == b'/' || *b == b'=')
        .count();
    if tok_len >= 8 {
        Some(slen.saturating_add(ws_len).saturating_add(tok_len))
    } else {
        None
    }
}

fn match_jwt(rest: &str) -> Option<usize> {
    let mut total = 0usize;
    let mut parts = 0usize;
    let mut cur = rest;
    for part_idx in 0..3 {
        let len = cur
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
            .count();
        if len < 8 {
            return None;
        }
        if part_idx < 2 && !cur.starts_with("eyJ") {
            return None;
        }
        total = total.saturating_add(len);
        parts = parts.saturating_add(1);
        cur = cur.get(len..)?;
        if part_idx < 2 {
            if !cur.starts_with('.') {
                return None;
            }
            total = total.saturating_add(1);
            cur = cur.get(1..)?;
        }
    }
    if parts == 3 {
        Some(total)
    } else {
        None
    }
}

fn match_known_token_prefix(rest: &str) -> Option<usize> {
    // Préfixes explicites à longueur minimale
    const PREFIX_RULES: &[(&str, usize)] = &[
        ("github_pat_", 16),
        ("ghp_", 12),
        ("gho_", 12),
        ("ghu_", 12),
        ("ghs_", 12),
        ("ghr_", 12),
        ("glpat-", 10),
        ("hvs.", 10),
        ("hvb.", 10),
        ("sk-", 16),
    ];
    for (prefix, min_body) in PREFIX_RULES {
        if let Some(after) = rest.strip_prefix(prefix) {
            let body_len = after.bytes().take_while(|b| is_token_char(*b)).count();
            if body_len >= *min_body {
                return Some(prefix.len().saturating_add(body_len));
            }
        }
    }

    // OpenBao / Vault legacy token `s.<alnum>=16+`
    if let Some(after) = rest.strip_prefix("s.") {
        let body_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        if body_len >= 16 {
            return Some(2usize.saturating_add(body_len));
        }
    }

    // Scaleway access/secret key `SCW[A-Z0-9]{10,}`
    if let Some(after) = rest.strip_prefix("SCW") {
        let body_len = after
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        if body_len >= 10 {
            return Some(3usize.saturating_add(body_len));
        }
    }

    // AWS Access Key ID `AKIA[A-Z0-9]{16}`
    if let Some(after) = rest.strip_prefix("AKIA") {
        let body_len = after
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        if body_len >= 16 {
            return Some(4usize.saturating_add(body_len));
        }
    }

    None
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

#[cfg(test)]
mod tests {
    use super::{redact_and_truncate, redact_secrets, truncate_utf8_bytes, REDACTED_MARKER};

    #[test]
    fn redacts_bearer_jwt_pem_github_scaleway_openbao_and_kv_secrets() {
        let raw = "\
Authorization: Bearer super_secret_token_99999\n\
jwt=__JWT__\n\
gh=ghp_1234567890abcdef1234567890\n\
gh2=github_pat_11ABCDEFGH0123456789_xyz987654321\n\
scw=SCW9876543210ABCDEF\n\
bao=hvs.CAESIJ0123456789abcdef\n\
bao_legacy=s.AbCdEfGhIjKlMnOpQrStUvWx\n\
DB_PASSWORD=__PWD__\n\
APP_SECRET=\"top-secret-value\"\n\
API_TOKEN: tok_abc123456789\n\
-----BEGIN OPENSSH PRIVATE KEY-----\n\
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAA=\n\
-----END OPENSSH PRIVATE KEY-----\n\
safe_line=hello-world\n";
        // Fixtures factices assemblées à l'exécution pour ne pas déclencher les scanners de secrets.
        let raw = raw
            .replace(
                "__JWT__",
                &[
                    "eyJhbGciOiJIUzI1NiJ9",
                    "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
                    "signaturePayloadXYZ123",
                ]
                .join("."),
            )
            .replace("__PWD__", "valeur-factice-123");

        let clean = redact_secrets(&raw);
        for leaked in [
            "super_secret_token_99999",
            "signaturePayloadXYZ123",
            "ghp_1234567890abcdef1234567890",
            "github_pat_11ABCDEFGH0123456789_xyz987654321",
            "SCW9876543210ABCDEF",
            "hvs.CAESIJ0123456789abcdef",
            "s.AbCdEfGhIjKlMnOpQrStUvWx",
            "valeur-factice-123",
            "top-secret-value",
            "tok_abc123456789",
            "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAA=",
        ] {
            assert!(
                !clean.contains(leaked),
                "le secret '{leaked}' n'a pas été masqué :\n{clean}"
            );
        }
        assert!(clean.contains(REDACTED_MARKER));
        assert!(clean.contains("safe_line=hello-world"));
        assert!(clean.contains("DB_PASSWORD=[REDACTED]"));
        assert!(clean.contains("APP_SECRET=\"[REDACTED]\""));
    }

    #[test]
    fn truncates_utf8_safely_without_panicking_on_multibyte_chars() {
        let s = "é".repeat(500);
        let (out, truncated) = truncate_utf8_bytes(&s, 128);
        assert!(truncated);
        assert!(out.len() <= 128);
        assert!(out.contains("tronqué"));

        let bounded = redact_and_truncate("token=ghp_1234567890abcdef1234567890", 64);
        assert!(!bounded.contains("ghp_"));
        assert!(bounded.contains(REDACTED_MARKER));
    }
}
