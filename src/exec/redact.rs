//! Filtre obligatoire anti-fuite de secrets et troncature bornée UTF-8 (EROM / D010 / D015).
//!
//! Appliqué systématiquement sur `stdout`, `stderr` et les détails d'audit AVANT persistance
//! SQLite et AVANT retour MCP/REST. Zéro dépendance regex lourde, zéro `unsafe`, zéro indexation paniquante.

pub const REDACTED_MARKER: &str = "[REDACTED]";

const PEM_BEGIN_PREFIX: &str = "-----BEGIN ";
const PEM_PRIVATE_KEY_SUFFIX: &str = "PRIVATE KEY-----";
const PEM_END_PREFIX: &str = "-----END ";

/// Fragments de noms de clés sensibles, comparés après mise en majuscules et remplacement des
/// tirets par des soulignés (`X-Api-Key` et `api-key` deviennent `X_API_KEY` et `API_KEY`).
const SECRET_KEY_FRAGMENTS: &[&str] = &[
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "CREDENTIAL",
    "API_KEY",
    "APIKEY",
    "PRIVATE_KEY",
    "ACCESS_KEY",
    "AUTH_KEY",
    "SIGNING_KEY",
    "ENCRYPTION_KEY",
    "MASTER_KEY",
    "CLIENT_SECRET",
];

/// En-têtes HTTP dont la valeur entière est un secret et court jusqu'à la fin de la ligne
/// (`Cookie: a=1; b=2`, `Authorization: token …`). Comparés par suffixe, pour ne pas masquer
/// une clé publique comme `authorization_endpoint`.
const LINE_VALUED_KEY_SUFFIXES: &[&str] = &["COOKIE", "AUTHORIZATION"];

/// Longueur maximale de l'autorité d'une URL inspectée à la recherche d'identifiants.
const MAX_URL_AUTHORITY_BYTES: usize = 512;

/// Masque les secrets connus avant toute persistance ou exposition :
/// - blocs PEM de clés privées ;
/// - paires clé/valeur dont le nom est sensible (`PASSWORD=`, `api-key:`, `X-Api-Key:`) ;
/// - en-têtes `Authorization`, `Proxy-Authorization`, `Cookie` et `Set-Cookie` ;
/// - schémas `Bearer`/`Basic`, JWT, identifiants placés dans une URL (`scheme://u:p@hôte`) ;
/// - jetons à préfixe connu (GitHub, GitLab, OpenBao, AWS, Scaleway, Slack, Google, Stripe,
///   npm, Hugging Face, Docker Hub, PyPI, SendGrid, DigitalOcean, `sk-*`).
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
        let line_valued = is_line_valued_key(key);
        if (line_valued || is_sensitive_key_name(key))
            && is_value_following(line, sep_idx, sep_char)
        {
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
            let quote_byte = bytes.get(val_start).copied().unwrap_or(0);

            if line_valued && quote_byte != b'"' && quote_byte != b'\'' {
                // En-tête HTTP : toute la fin de ligne est secrète. Si l'en-tête est lui-même
                // entre guillemets (`curl -H "Cookie: a=1; b=2" https://…`), la valeur s'arrête
                // au guillemet fermant pour préserver la suite de la commande.
                let val_end = line_valued_end(bytes, key_start, val_start);
                let value = line.get(val_start..val_end).unwrap_or("");
                if let Some(scheme) = auth_scheme_word(value) {
                    out.push_str(scheme);
                    out.push(' ');
                }
                out.push_str(REDACTED_MARKER);
                cursor = val_end;
                continue;
            }

            // Consomme la valeur (entre guillemets ou jusqu'au prochain délimiteur blanc/virgule/point-virgule/accolade).
            let val_end = find_kv_value_end(bytes, val_start);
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

fn normalized_key_name(key: &str) -> String {
    key.to_ascii_uppercase().replace('-', "_")
}

fn is_sensitive_key_name(key: &str) -> bool {
    if key.len() < 5 {
        return false;
    }
    let upper = normalized_key_name(key);
    SECRET_KEY_FRAGMENTS.iter().any(|frag| upper.contains(frag))
}

fn is_line_valued_key(key: &str) -> bool {
    let upper = normalized_key_name(key);
    LINE_VALUED_KEY_SUFFIXES
        .iter()
        .any(|suffix| upper.ends_with(suffix))
}

/// Fin de la valeur d'un en-tête à valeur de ligne : la fin de la ligne, ou le guillemet fermant
/// quand la clé est précédée d'un guillemet ouvrant.
fn line_valued_end(bytes: &[u8], key_start: usize, val_start: usize) -> usize {
    let opening = key_start
        .checked_sub(1)
        .and_then(|idx| bytes.get(idx))
        .copied()
        .filter(|b| *b == b'"' || *b == b'\'');
    let Some(quote) = opening else {
        return bytes.len();
    };
    bytes
        .get(val_start..)
        .and_then(|tail| tail.iter().position(|b| *b == quote))
        .map_or(bytes.len(), |rel| val_start.saturating_add(rel))
}

/// Renvoie le schéma d'authentification en tête de valeur (`Bearer`, `Basic`, `token`) pour le
/// conserver dans la sortie : il aide au diagnostic et ne révèle rien.
fn auth_scheme_word(value: &str) -> Option<&str> {
    let (word, rest) = value.split_once(' ')?;
    let is_scheme = !word.is_empty()
        && word.len() <= 24
        && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (is_scheme && !rest.trim().is_empty()).then_some(word)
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

        // 3. Préfixes de jetons connus (table `PREFIX_RULES`)
        if is_word_boundary_before(bytes, i) {
            if let Some(tok_len) = match_known_token_prefix(rest) {
                out.push_str(REDACTED_MARKER);
                i = i.saturating_add(tok_len);
                continue;
            }
        }

        // 4. Identifiants dans une URL : `scheme://utilisateur:motdepasse@hôte`
        if let Some(after_scheme) = rest.strip_prefix("://") {
            if let Some(userinfo_len) = match_url_userinfo(after_scheme) {
                out.push_str("://");
                out.push_str(REDACTED_MARKER);
                i = i.saturating_add(3).saturating_add(userinfo_len);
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

/// Longueur des identifiants (`utilisateur:motdepasse`) placés avant le dernier `@` de l'autorité
/// d'une URL, ou `None` si l'autorité n'en contient pas.
fn match_url_userinfo(after_scheme: &str) -> Option<usize> {
    let mut last_at = None;
    for (idx, b) in after_scheme.bytes().enumerate() {
        if idx >= MAX_URL_AUTHORITY_BYTES
            || b.is_ascii_whitespace()
            || matches!(b, b'/' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'`')
        {
            break;
        }
        if b == b'@' {
            last_at = Some(idx);
        }
    }
    last_at.filter(|idx| *idx > 0)
}

/// Alphabet du corps d'un jeton à préfixe connu.
#[derive(Clone, Copy)]
enum TokenBody {
    /// Alphanumérique, `_`, `-` et `.`.
    Loose,
    /// Alphanumérique strict : évite de prendre un nom de variable (`npm_config_…`) pour un jeton.
    Alnum,
    /// Majuscules et chiffres.
    UpperDigits,
}

impl TokenBody {
    fn accepts(self, b: u8) -> bool {
        match self {
            Self::Loose => is_token_char(b),
            Self::Alnum => b.is_ascii_alphanumeric(),
            Self::UpperDigits => b.is_ascii_uppercase() || b.is_ascii_digit(),
        }
    }
}

/// Préfixes de jetons connus : (préfixe, longueur minimale du corps, alphabet du corps).
const PREFIX_RULES: &[(&str, usize, TokenBody)] = &[
    // GitHub
    ("github_pat_", 16, TokenBody::Loose),
    ("ghp_", 12, TokenBody::Loose),
    ("gho_", 12, TokenBody::Loose),
    ("ghu_", 12, TokenBody::Loose),
    ("ghs_", 12, TokenBody::Loose),
    ("ghr_", 12, TokenBody::Loose),
    // GitLab
    ("glpat-", 10, TokenBody::Loose),
    ("gldt-", 10, TokenBody::Loose),
    ("glrt-", 10, TokenBody::Loose),
    // OpenBao / Vault (dont l'ancien format `s.<alphanumérique>`)
    ("hvs.", 10, TokenBody::Loose),
    ("hvb.", 10, TokenBody::Loose),
    ("s.", 16, TokenBody::Alnum),
    // Scaleway et AWS
    ("SCW", 10, TokenBody::UpperDigits),
    ("AKIA", 16, TokenBody::UpperDigits),
    ("ASIA", 16, TokenBody::UpperDigits),
    // Fournisseurs d'IA et de paiement (`sk-…`, Stripe)
    ("sk-", 16, TokenBody::Loose),
    ("sk_live_", 16, TokenBody::Alnum),
    ("sk_test_", 16, TokenBody::Alnum),
    ("rk_live_", 16, TokenBody::Alnum),
    ("rk_test_", 16, TokenBody::Alnum),
    ("whsec_", 16, TokenBody::Alnum),
    // Slack
    ("xoxb-", 10, TokenBody::Loose),
    ("xoxp-", 10, TokenBody::Loose),
    ("xoxa-", 10, TokenBody::Loose),
    ("xoxr-", 10, TokenBody::Loose),
    ("xoxs-", 10, TokenBody::Loose),
    ("xoxe-", 10, TokenBody::Loose),
    ("xapp-", 10, TokenBody::Loose),
    // Google
    ("AIza", 30, TokenBody::Loose),
    ("ya29.", 20, TokenBody::Loose),
    // Registres et hébergeurs
    ("npm_", 36, TokenBody::Alnum),
    ("hf_", 30, TokenBody::Alnum),
    ("dckr_pat_", 20, TokenBody::Loose),
    ("pypi-", 30, TokenBody::Loose),
    ("dop_v1_", 40, TokenBody::Alnum),
    ("SG.", 30, TokenBody::Loose),
];

fn match_known_token_prefix(rest: &str) -> Option<usize> {
    PREFIX_RULES.iter().find_map(|(prefix, min_body, body)| {
        let after = rest.strip_prefix(prefix)?;
        let body_len = after.bytes().take_while(|b| body.accepts(*b)).count();
        (body_len >= *min_body).then(|| prefix.len().saturating_add(body_len))
    })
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

    /// Assemble un faux secret à l'exécution : le motif complet n'apparaît jamais dans les
    /// sources, ce qui évite les faux positifs des scanners de secrets.
    fn fake(parts: &[&str]) -> String {
        parts.concat()
    }

    #[test]
    fn redacts_http_auth_and_cookie_headers_up_to_end_of_line() {
        let sid = fake(&["A1b2", "C3d4", "E5f6"]);
        let auth = fake(&["Zz9", "Yy8", "Xx7"]);
        let pat = fake(&["gh", "p_", "0123456789abcdefghij"]);
        let cookie = format!("sid={sid}; theme=dark; auth={auth}");
        let raw = format!(
            "Cookie: {cookie}\n\
< Set-Cookie: {cookie}; Path=/; HttpOnly\n\
authorization: token {pat}\n\
Proxy-Authorization: Digest username=\"bob\", response=\"{auth}\"\n\
curl -H \"Cookie: {cookie}\" https://example.org/api\n\
{{\"Authorization\": \"Bearer {sid}{auth}\", \"retries\": 3}}\n\
authorization_endpoint: https://idp.example.org/authorize\n"
        );

        let clean = redact_secrets(&raw);
        for leaked in [sid.as_str(), auth.as_str(), pat.as_str(), "theme=dark"] {
            assert!(
                !clean.contains(leaked),
                "'{leaked}' n'a pas été masqué :\n{clean}"
            );
        }
        assert!(clean.contains("Cookie: [REDACTED]\n"), "{clean}");
        assert!(clean.contains("< Set-Cookie: [REDACTED]\n"), "{clean}");
        assert!(
            clean.contains("authorization: token [REDACTED]\n"),
            "{clean}"
        );
        assert!(
            clean.contains("Proxy-Authorization: Digest [REDACTED]\n"),
            "{clean}"
        );
        // La suite de la commande et les clés voisines restent lisibles.
        assert!(
            clean.contains("curl -H \"Cookie: [REDACTED]\" https://example.org/api"),
            "{clean}"
        );
        assert!(
            clean.contains("\"Authorization\": \"[REDACTED]\", \"retries\": 3"),
            "{clean}"
        );
        assert!(
            clean.contains("authorization_endpoint: https://idp.example.org/authorize"),
            "{clean}"
        );
    }

    #[test]
    fn redacts_hyphenated_keys_and_credentials_embedded_in_urls() {
        let key = fake(&["k3y", "-Factice-", "0001"]);
        let pwd = fake(&["mot", "2passe", "Factice"]);
        let raw = format!(
            "X-Api-Key: {key}\n\
api-key={key}\n\
passphrase={pwd}\n\
DATABASE_URL=postgres://app:{pwd}@db.example.org:5432/app\n\
git clone https://{key}@git.example.org/org/repo.git\n\
amqp://invite:p@ss:{pwd}@mq.example.org/vhost\n\
doc : https://example.org/guide?page=2#ancre et ssh git@git.example.org:org/repo.git\n"
        );

        let clean = redact_secrets(&raw);
        for leaked in [key.as_str(), pwd.as_str(), "app:", "invite:"] {
            assert!(
                !clean.contains(leaked),
                "'{leaked}' n'a pas été masqué :\n{clean}"
            );
        }
        assert!(clean.contains("X-Api-Key: [REDACTED]\n"), "{clean}");
        assert!(clean.contains("api-key=[REDACTED]\n"), "{clean}");
        assert!(clean.contains("passphrase=[REDACTED]\n"), "{clean}");
        assert!(
            clean.contains("DATABASE_URL=postgres://[REDACTED]@db.example.org:5432/app"),
            "{clean}"
        );
        assert!(
            clean.contains("https://[REDACTED]@git.example.org/org/repo.git"),
            "{clean}"
        );
        assert!(
            clean.contains("amqp://[REDACTED]@mq.example.org/vhost"),
            "{clean}"
        );
        // Une URL sans identifiants et une adresse de dépôt SSH ne sont pas touchées.
        assert!(
            clean.contains("https://example.org/guide?page=2#ancre"),
            "{clean}"
        );
        assert!(
            clean.contains("git@git.example.org:org/repo.git"),
            "{clean}"
        );
    }

    #[test]
    fn redacts_provider_tokens_by_prefix_without_eating_variable_names() {
        let tokens = [
            fake(&["xox", "b-", "123456789012-ABCDEFGHIJKLMNOP"]),
            fake(&["xap", "p-", "1-A0123456789-abcdef"]),
            fake(&["AI", "za", "SyA-0123456789abcdefghijklmnopqrstu"]),
            fake(&["ya", "29.", "a0AfH6SMBx0123456789abcdef"]),
            fake(&["sk", "_live_", "0123456789abcdefABCDEFGH"]),
            fake(&["wh", "sec_", "0123456789abcdefABCDEFGH"]),
            fake(&["np", "m_", "0123456789abcdefghijABCDEFGHIJ012345"]),
            fake(&["h", "f_", "abcdefghijABCDEFGHIJ0123456789abcd"]),
            fake(&["dckr", "_pat_", "0123456789abcdefABCDEFGHIJK"]),
            fake(&["py", "pi-", "AgEIcHlwaS5vcmc0123456789abcdefABCDEFGH"]),
            fake(&["dop", "_v1_", &"0123456789abcdef".repeat(4)]),
            fake(&["S", "G.", "0123456789abcdefABCDEF.0123456789abcdefABCDEF"]),
            fake(&["AS", "IA", "ABCDEFGHIJ012345"]),
            fake(&["gl", "rt-", "0123456789abcdefghij"]),
        ];
        let mut raw = String::new();
        for (idx, tok) in tokens.iter().enumerate() {
            raw.push_str(&format!("valeur{idx} {tok} fin\n"));
        }
        raw.push_str("npm_config_user_agent=npm/10 node/v22\n");
        raw.push_str("npm_package_dependencies_serde=1\n");

        let clean = redact_secrets(&raw);
        for tok in &tokens {
            assert!(
                !clean.contains(tok.as_str()),
                "'{tok}' n'a pas été masqué :\n{clean}"
            );
        }
        assert_eq!(clean.matches(REDACTED_MARKER).count(), tokens.len());
        assert!(clean.contains("valeur0 [REDACTED] fin"), "{clean}");
        assert!(clean.contains("npm_config_user_agent=npm/10 node/v22"));
        assert!(clean.contains("npm_package_dependencies_serde=1"));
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
