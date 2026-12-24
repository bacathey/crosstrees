//! Policy firewall: sensitive-path rules enforced before any payload leaves
//! a trusted node (ARCHITECTURE §8 — fleet dispatch is the egress point in
//! v1; local runs execute on the operator's own machine and are trusted).
//!
//! Conservative defaults ship in [`DEFAULT_SENSITIVE_PATTERNS`]; operators
//! extend (never remove, in v1) via the `sensitive_path_rules` setting — one
//! pattern per line, merged by [`merge_patterns`].
//!
//! Matching is deliberately simple — no regex dependency:
//! * a pattern **without** `/` matches any single path segment (basename or
//!   directory) of a candidate path;
//! * a pattern **with** `/` matches the whole path, segment by segment;
//! * `*` is a wildcard within a segment.
//!
//! [`scan_payload`] extracts path-like tokens from free-form text (a work
//! order's goal/acceptance criteria) and reports the ones a pattern hits.
//! Over-blocking is the safe direction: a blocked dispatch stays in the pool
//! and raises an operator-visible `policy_firewall` blocker.

/// Default sensitive patterns: credential files, key material, and private
/// config directories. Chosen to be distinctive — generic English words stay
/// out, so prose in a work order body doesn't trip the wire.
pub const DEFAULT_SENSITIVE_PATTERNS: [&str; 14] = [
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    ".aws",
    ".ssh",
    ".gnupg",
    ".netrc",
    ".git-credentials",
];

/// Merge the defaults with operator-supplied extra patterns (one per line;
/// blank lines ignored). Extra patterns extend, they never subtract.
pub fn merge_patterns(extra: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = DEFAULT_SENSITIVE_PATTERNS
        .iter()
        .map(|p| p.to_string())
        .collect();
    if let Some(extra) = extra {
        for line in extra.lines() {
            let t = line.trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// Glob-match a single path segment against a pattern (no `/` in either).
fn segment_matches(segment: &str, pattern: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    // A pattern without `*` is an exact segment match.
    if parts.len() == 1 {
        return segment == parts[0];
    }
    let mut rest = segment;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !rest.starts_with(part) {
                return false;
            }
            rest = &rest[part.len()..];
        } else if i == parts.len() - 1 {
            // Last part: the remainder must end with it.
            if !rest.ends_with(part) {
                return false;
            }
            return true;
        } else {
            // Middle parts are not supported by the simple scanner; require
            // them to appear in order.
            if let Some(pos) = rest.find(part) {
                rest = &rest[pos + part.len()..];
            } else {
                return false;
            }
        }
    }
    true
}

/// Is this path sensitive under the given patterns?
pub fn path_is_sensitive(path: &str, patterns: &[String]) -> bool {
    let normalized = path.replace('\\', "/");
    let segments: Vec<&str> = normalized
        .split('/')
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect();
    if segments.is_empty() {
        return false;
    }
    patterns.iter().any(|pattern| {
        let pattern = pattern.replace('\\', "/");
        if pattern.contains('/') {
            // Whole-path pattern: same segment count, each segment matches.
            let pat_segments: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
            pat_segments.len() == segments.len()
                && pat_segments
                    .iter()
                    .zip(segments.iter())
                    .all(|(p, s)| segment_matches(s, p))
        } else {
            segments.iter().any(|s| segment_matches(s, &pattern))
        }
    })
}

/// Characters that delimit path-like tokens in free-form text.
fn is_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\''
                | '`'
                | '<'
                | '>'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | ','
                | ';'
                | '='
                | '|'
        )
}

/// Scan free-form payload text for path-like tokens that hit a sensitive
/// pattern. Returns the matched tokens (deduplicated, in order of appearance).
pub fn scan_payload(text: &str, patterns: &[String]) -> Vec<String> {
    let mut hits: Vec<String> = Vec::new();
    for raw in text.split(is_delimiter) {
        // Trim trailing sentence punctuation that would break the match.
        let token = raw.trim_end_matches(['.', ':', '!', '?']);
        if token.is_empty()
            || !token.contains(|c: char| c.is_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        // Only path-shaped candidates: anything with a `/`, a leading `.` or
        // `~`, or a dotted/bare filename token.
        let path_like = token.contains('/')
            || token.starts_with('.')
            || token.starts_with('~')
            || token.contains('.');
        if !path_like {
            continue;
        }
        if path_is_sensitive(token, patterns) && !hits.iter().any(|h| h == token) {
            hits.push(token.to_string());
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns() -> Vec<String> {
        merge_patterns(None)
    }

    #[test]
    fn defaults_cover_keys_env_and_private_dirs() {
        let p = patterns();
        for path in [
            ".env",
            "config/.env.local",
            "/home/op/.ssh/id_rsa",
            "~/.aws/credentials.json",
            "certs/server.pem",
            "keys/signing.key",
            ".git-credentials",
        ] {
            assert!(path_is_sensitive(path, &p), "{path} should be sensitive");
        }
    }

    #[test]
    fn ordinary_paths_stay_clear() {
        let p = patterns();
        for path in [
            "src/main.rs",
            "docs/ARCHITECTURE.md",
            "crates/crosstrees-store/migrations/0009_notifications.sql",
            "README.md",
            "monkey.py",
        ] {
            assert!(!path_is_sensitive(path, &p), "{path} should be clear");
        }
    }

    #[test]
    fn whole_path_patterns_match_segmentwise() {
        let mut p = patterns();
        p.push("config/keys/*".into());
        // Tokens chosen so no default pattern matches: only the whole-path
        // pattern can hit them, so depth genuinely matters.
        assert!(path_is_sensitive("config/keys/deploy-list", &p));
        assert!(path_is_sensitive("config/keys/anything", &p));
        assert!(!path_is_sensitive("keys/deploy-list", &p), "depth matters");
        assert!(!path_is_sensitive("config/keys/deep/inner", &p));
        // Defaults still apply alongside the extension.
        assert!(path_is_sensitive("config/keys/prod.pem", &p));
    }

    #[test]
    fn operator_patterns_extend_the_defaults() {
        let p = merge_patterns(Some("vault.toml\n\n*.sqlite\n"));
        assert!(path_is_sensitive("config/vault.toml", &p));
        assert!(path_is_sensitive("data/live.sqlite", &p));
        // Defaults survive the merge.
        assert!(path_is_sensitive(".env", &p));
    }

    #[test]
    fn scan_finds_paths_in_prose_but_not_the_word_secrets() {
        let p = patterns();
        let hits = scan_payload(
            "rotate the credentials in ~/.ssh/id_ed25519 and .env before the deploy; \
             the secrets handling story is fine",
            &p,
        );
        assert!(hits.contains(&"~/.ssh/id_ed25519".to_string()));
        assert!(hits.contains(&".env".to_string()));
        assert!(!hits.iter().any(|h| h == "secrets"), "prose stays clear");
    }

    #[test]
    fn scan_deduplicates_and_ignores_punctuation_wrappers() {
        let p = patterns();
        let hits = scan_payload("see .env and \".env\" and (.env)", &p);
        assert_eq!(hits, vec![".env".to_string()]);
    }
}
