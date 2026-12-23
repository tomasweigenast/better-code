//! Hides the obvious secrets before text is saved or sent to a model.
//! Idempotent: redacting twice gives the same text as once.

use std::sync::LazyLock;

use regex::Regex;

/// Secrets with a recognizable shape. They run after the key-value pass,
/// which never touches a value that is already redacted.
static TOKEN_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    let pattern = |re: &str| Regex::new(re).expect("a fixed pattern");
    vec![
        (
            pattern(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----"),
            "[REDACTED PRIVATE KEY]",
        ),
        (pattern(r"AKIA[0-9A-Z]{16}"), "[REDACTED AWS KEY]"),
        (pattern(r"gh[pousr]_[A-Za-z0-9]{30,}"), "[REDACTED GITHUB TOKEN]"),
        (pattern(r"github_pat_[A-Za-z0-9_]{30,}"), "[REDACTED GITHUB TOKEN]"),
        (pattern(r"glpat-[A-Za-z0-9_-]{20,}"), "[REDACTED GITLAB TOKEN]"),
        (pattern(r"npm_[A-Za-z0-9]{30,}"), "[REDACTED NPM TOKEN]"),
        (pattern(r"sk-[A-Za-z0-9_-]{20,}"), "[REDACTED API KEY]"),
        (pattern(r"\b[srp]k_(live|test)_[A-Za-z0-9]{16,}"), "[REDACTED API KEY]"),
        (pattern(r"AIza[A-Za-z0-9_-]{35}"), "[REDACTED API KEY]"),
        (pattern(r"xox[baprs]-[A-Za-z0-9-]{10,}"), "[REDACTED SLACK TOKEN]"),
        (pattern(r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"), "[REDACTED JWT]"),
        (pattern(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]{16,}"), "Bearer [REDACTED]"),
        // Credentials in a URL: scheme://user:pass@host
        (pattern(r"([a-zA-Z][a-zA-Z0-9+.-]*://)[^\s/@:]+:[^\s/@]+@"), "${1}[REDACTED]@"),
    ]
});

/// `key: value`, `key=value` or `"key": "value"` for credential keys. Group 1
/// is the key, 2 the separator, 3 an optional auth scheme, 4 the value.
static KEY_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|authorization)("?\s*[:=]\s*)((?:(?:bearer|basic)\s+)?)("[^"]*"|'[^']*'|[^\s"',;]+)"#,
    )
    .expect("a fixed pattern")
});

/// Replaces the obvious secrets in `text`. Keyed values are redacted only
/// when they look like a credential (see [`secret_like`]), so prose such as
/// "token: how it is rotated" stays as it is.
pub fn redact(text: &str) -> String {
    let mut out = redact_key_values(text);
    for (re, replacement) in TOKEN_PATTERNS.iter() {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    out
}

fn redact_key_values(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for caps in KEY_VALUE.captures_iter(text) {
        let (Some(key), Some(value)) = (caps.get(1), caps.get(4)) else {
            continue;
        };
        let raw = value.as_str();
        if raw.starts_with("[REDACTED") {
            continue;
        }
        let authorization = key.as_str().eq_ignore_ascii_case("authorization");
        if !authorization && !secret_like(raw) {
            continue;
        }
        out.push_str(&text[last..value.start()]);
        match raw.chars().next() {
            // Quoted values keep their quotes.
            Some(q @ ('"' | '\'')) => {
                out.push(q);
                out.push_str("[REDACTED]");
                out.push(q);
            }
            _ => out.push_str("[REDACTED]"),
        }
        last = value.end();
    }
    out.push_str(&text[last..]);
    out
}

/// Whether a value after a credential key is a secret: any quoted value, a
/// long one, one with a digit (`hunter2`), or a medium one with a symbol.
/// Short plain words after "token:" are prose.
fn secret_like(value: &str) -> bool {
    if value.starts_with('"') || value.starts_with('\'') {
        return true;
    }
    let n = value.chars().count();
    if n >= 16 {
        return true;
    }
    let has_digit = value.chars().any(|c| c.is_ascii_digit());
    let has_symbol = value.chars().any(|c| "-_./+=@#$%!*&^~".contains(c));
    (has_digit && n >= 4) || (has_symbol && n >= 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases of TestRedactCombinations in the Go version.
    #[test]
    fn redacts_each_combination_of_key_and_value() {
        let cases = [
            (concat!("Token: ", "sk-", "abcdefghijklmnopqrstuvwx"), "Token: [REDACTED]"),
            (concat!("token=", "sk-", "abcdefghijklmnopqrstuvwx"), "token=[REDACTED]"),
            ("Authorization: Bearer abc", "Authorization: Bearer [REDACTED]"),
            ("Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123", "Authorization: Bearer [REDACTED]"),
            (r#"password="a b c""#, r#"password="[REDACTED]""#),
            ("password='hunter two'", "password='[REDACTED]'"),
            (r#"{"password": "x y", "user": "ana"}"#, r#"{"password": "[REDACTED]", "user": "ana"}"#),
            (concat!(r#"{"api_key": "abc"#, "123def456\"}"), r#"{"api_key": "[REDACTED]"}"#),
            ("https://ana:s3cr3tpass@db.example.com/x", "https://[REDACTED]@db.example.com/x"),
            (concat!("api_key=", "AKIA", "ABCDEFGHIJKLMNOP"), "api_key=[REDACTED]"),
            ("password=hunter2", "password=[REDACTED]"),
            ("Authorization: abc", "Authorization: [REDACTED]"),
            (concat!("secret: ", "ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"), "secret: [REDACTED]"),
        ];
        for (input, want) in cases {
            assert_eq!(redact(input), want, "input {input:?}");
        }
    }

    #[test]
    fn redacts_tokens_of_other_services_by_their_shape() {
        // In two parts, so that nobody takes them for real ones.
        for (start, rest) in [
            ("glpat-", "abcdefghij0123456789"),
            ("npm_", "abcdefghijklmnopqrstuvwxyz0123456789"),
            ("sk_live_", "abcdefghij0123456789"),
            ("AIza", "SyAbcdefghijklmnopqrstuvwxyz0123456"),
        ] {
            let text = redact(&format!("usa {start}{rest} ahí"));
            assert!(text.starts_with("usa [REDACTED") && text.ends_with("] ahí"), "{text}");
        }
    }

    /// The cases of TestRedactKeepsProse in the Go version.
    #[test]
    fn keeps_prose_that_only_names_a_credential() {
        for text in [
            "token: how it is rotated",
            "password = required field",
            "El campo token: se rota cada 90 días",
            "secret: required",
            "Usar Bearer tokens en el header",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    /// The cases of TestRedactIsIdempotent in the Go version.
    #[test]
    fn redacting_twice_is_redacting_once() {
        for text in
            [concat!("Token: ", "sk-", "abcdefghijklmnopqrstuvwx"), "password=\"a b\"", "https://u:p@h"]
        {
            let once = redact(text);
            assert_eq!(redact(&once), once, "input {text:?}");
        }
    }

    /// Cases of TestRedactionBeforeStore in the Go version.
    #[test]
    fn redacts_aws_bearer_and_password_in_one_text() {
        let got = redact(concat!(
            "token ",
            "AKIA",
            "IOSFODNN7EXAMPLE",
            " password=hunter2 Bearer abcdefghijklmnop1234"
        ));
        for leak in [concat!("AKIA", "IOSFODNN7EXAMPLE"), "hunter2", "abcdefghijklmnop1234"] {
            assert!(!got.contains(leak), "{leak} survived: {got}");
        }
        assert!(redact(&format!("ghp_{}", "a".repeat(36))).contains("REDACTED"));
    }

    #[test]
    fn redacts_private_key_blocks() {
        let key = concat!("-----BEGIN RSA PRIVATE ", "KEY-----\nMIIB\n-----END RSA PRIVATE KEY-----");
        assert_eq!(redact(&format!("key: {key} end")), "key: [REDACTED PRIVATE KEY] end");
    }
}
