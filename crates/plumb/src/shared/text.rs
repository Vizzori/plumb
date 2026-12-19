//! Source and request text: what a model may read, how code is compared, and path patterns.

use sha2::{Digest, Sha256};

/// `sha256:<hex>` of some bytes.
pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

/// Request text as a model may read it: hidden HTML comments and invisible characters removed
/// (REVIEW-UNTRUSTED).
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.chars().filter(|c| !is_invisible(*c)).collect()
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}'
    ) || ('\u{E0000}'..='\u{E007F}').contains(&c)
}

/// Code with all whitespace removed, so layout changes do not change what it is.
pub fn normalize_code(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A claim's words, lowercased, without punctuation.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Lines `start..=end` (1-based) of `text`.
pub fn lines(text: &str, start: u32, end: u32) -> String {
    text.lines()
        .skip(start.saturating_sub(1) as usize)
        .take((end.saturating_sub(start) + 1) as usize)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Glob match with `*` (within a path segment) and `**` (any depth). A pattern that ends with
/// `/` covers everything under it.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', rest @ ..] => {
                let rest = rest.strip_prefix(b"/").unwrap_or(rest);
                (0..=s.len()).any(|i| go(rest, &s[i..]))
            }
            [b'*', rest @ ..] => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| go(rest, &s[i..])),
            [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    let pattern = if pattern.ends_with('/') {
        format!("{pattern}**")
    } else {
        pattern.to_string()
    };
    go(pattern.as_bytes(), path.as_bytes())
}

/// URLs in a text.
pub fn urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for scheme in ["http://", "https://"] {
        let mut rest = text;
        while let Some(i) = rest.find(scheme) {
            let tail = &rest[i..];
            let end = tail
                .find(|c: char| c.is_whitespace() || "\"'<>)]".contains(c))
                .unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ';']).to_string();
            if !out.contains(&url) {
                out.push(url);
            }
            rest = &tail[end..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_removes_comments_and_invisible_characters() {
        assert_eq!(sanitize("a<!-- hidden -->b\u{200B}c"), "abc");
        assert_eq!(sanitize("x<!-- unterminated"), "x");
    }

    #[test]
    fn globs() {
        assert!(glob_matches("src/api/dto/**", "src/api/dto/a/b.rs"));
        assert!(glob_matches("src/api/dto/", "src/api/dto/x.rs"));
        assert!(!glob_matches("src/api/dto/**", "src/domain/x.rs"));
        assert!(glob_matches("src/*.rs", "src/a.rs"));
        assert!(!glob_matches("src/*.rs", "src/a/b.rs"));
    }

    #[test]
    fn finds_urls() {
        assert_eq!(
            urls("see http://x.test/a. and https://y.test/b"),
            vec!["http://x.test/a", "https://y.test/b"]
        );
    }

    #[test]
    fn normalizes_code() {
        assert_eq!(normalize_code("  let a =  b;\n"), "leta=b;");
    }
}
