//! Secret redaction for stored inputs and errors (port of redact.go). Go's
//! RE2 `\b` and `\s` are ASCII; here they are spelled out so they stay ASCII.
//! Rules compile as ASCII byte regexes: Unicode tables cost ~4 ms per hook
//! call. Every pattern edge is an ASCII byte, so a match never splits a UTF-8
//! sequence; `(?i)` no longer folds U+212A/U+017F as RE2 does.

use std::sync::OnceLock;

use regex::bytes::{Regex, RegexBuilder};

const REDACTED: &str = "[REDACTED]";

/// Order matters: assignments and flags run before the bare-token patterns
/// so the key name survives and only the value is replaced.
/// A rule: pattern, replacement, and literals the pattern cannot match
/// without (every group needs one of its members, ASCII-lowercased), so a
/// rule is compiled only for inputs that could hit it.
type Rule = (
    &'static str,
    &'static str,
    &'static [&'static [&'static str]],
);

const RULES: &[Rule] = &[
    (
        r#"(?i)(?-u:\b)([a-z][a-z0-9+.-]*://)[^/\t\n\x0C\r :@'"]+:[^/\t\n\x0C\r @'"]+@"#,
        "${1}[REDACTED]@",
        &[&["://"], &["@"]],
    ),
    (
        r#"(?i)(authorization:[\t\n\x0C\r ]*)[^"'\n]+"#,
        "${1}[REDACTED]",
        &[&["authorization:"]],
    ),
    (
        r#"(?i)(?-u:\b)([a-z-]*(?:api-?key|token|secret|password)[a-z-]*:[\t\n\x0C\r ]*)[^\t\n\x0C\r "']+"#,
        "${1}[REDACTED]",
        &[
            &[":"],
            &["apikey", "api-key", "token", "secret", "password"],
        ],
    ),
    (
        r#"(?i)("[a-z0-9_-]*(?:token|secret|password|passwd|key)[a-z0-9_-]*"[\t\n\x0C\r ]*:[\t\n\x0C\r ]*)"[^"]*""#,
        "${1}\"[REDACTED]\"",
        &[&["\""], &[":"], &["token", "secret", "passw", "key"]],
    ),
    (
        r"(?i)(?-u:\b)(bearer[\t\n\x0C\r ]+)[a-z0-9._~+/=-]+",
        "${1}[REDACTED]",
        &[&["bearer"]],
    ),
    (
        r#"(?i)(?-u:\b)([a-z0-9_]*(?:token|secret|password|passwd|key)[a-z0-9_]*[\t\n\x0C\r ]*=[\t\n\x0C\r ]*)("[^"]*"|'[^']*'|[^\t\n\x0C\r ;&|]+)"#,
        "${1}[REDACTED]",
        &[&["="], &["token", "secret", "passw", "key"]],
    ),
    (
        r#"(?i)(--?(?:password|passwd|pass|token|secret|api-?key)(?:=|[\t\n\x0C\r ]+))("[^"]*"|'[^']*'|[^\t\n\x0C\r ;&|]+)"#,
        "${1}[REDACTED]",
        &[&["-"], &["pass", "token", "secret", "api"]],
    ),
    (
        r#"([\t\n\x0C\r ]-u[\t\n\x0C\r ]+)[^\t\n\x0C\r :'"]+:[^\t\n\x0C\r '"]+"#,
        "${1}[REDACTED]",
        &[&["-u"]],
    ),
    (r"(?-u:\b)AKIA[0-9A-Z]{16}(?-u:\b)", REDACTED, &[&["akia"]]),
    (r"(?-u:\b)gh[pousr]_[A-Za-z0-9]{20,}", REDACTED, &[&["gh"]]),
    (
        r"(?-u:\b)github_pat_[A-Za-z0-9_]{20,}",
        REDACTED,
        &[&["github_pat_"]],
    ),
    (r"(?-u:\b)sk-[A-Za-z0-9_-]{16,}", REDACTED, &[&["sk-"]]),
    (
        r"(?-u:\b)xox[abprs]-[A-Za-z0-9-]{10,}",
        REDACTED,
        &[&["xox"]],
    ),
    (
        r"(?-u:\b)eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+",
        REDACTED,
        &[&["eyj"], &["."]],
    ),
];

fn compiled(i: usize) -> Option<&'static Regex> {
    static R: [OnceLock<Option<Regex>>; RULES.len()] = [const { OnceLock::new() }; RULES.len()];
    R.get(i)?
        .get_or_init(|| {
            RegexBuilder::new(RULES.get(i)?.0)
                .unicode(false)
                .build()
                .ok()
        })
        .as_ref()
}

fn may_match(lower: &[u8], needs: &[&[&str]]) -> bool {
    needs.iter().all(|any| {
        any.iter()
            .any(|n| lower.windows(n.len()).any(|w| w == n.as_bytes()))
    })
}

pub fn redact(s: &str) -> String {
    let mut out = s.as_bytes().to_vec();
    for (i, (_, repl, needs)) in RULES.iter().enumerate() {
        if !may_match(&out.to_ascii_lowercase(), needs) {
            continue;
        }
        if let Some(re) = compiled(i).filter(|re| re.is_match(&out)) {
            out = re.replace_all(&out, repl.as_bytes()).into_owned();
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// At most `n` bytes, never splitting a UTF-8 sequence.
pub fn truncate(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut n = n;
    while n > 0 && !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_compiles() {
        assert!((0..RULES.len()).all(|i| compiled(i).is_some()));
    }

    /// The prefilter only skips inputs the rule cannot match: with it off,
    /// redaction of the corpus and the secrets below is unchanged.
    #[test]
    fn prefilter_needs_are_lowercase_and_necessary() {
        for (_, _, needs) in RULES {
            for n in needs.iter().flat_map(|g| g.iter()) {
                assert_eq!(*n, n.to_ascii_lowercase());
            }
        }
        let corpus: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("testdata/corpus.json")).unwrap_or_default();
        assert!(corpus.len() > 100);
        for v in &corpus {
            let input = v.as_str().or_else(|| v["in"].as_str()).unwrap_or_default();
            let mut full = input.as_bytes().to_vec();
            for (i, (_, repl, _)) in RULES.iter().enumerate() {
                if let Some(re) = compiled(i) {
                    full = re.replace_all(&full, repl.as_bytes()).into_owned();
                }
            }
            assert_eq!(redact(input).as_bytes(), full.as_slice(), "{input}");
        }
    }

    /// Go's parse_test secrets, assembled from parts so no source line looks
    /// like a real token.
    #[test]
    fn secrets_never_survive() {
        let aws = concat!("AK", "IA", "ABCDEFGHIJKLMNOP");
        let gh = concat!("gh", "p_", "abcdefghijklmnopqrstuvwxyz0123");
        let pat = concat!("github", "_pat_", "11ABCDEFG0123456789_abcdefghijklmnop");
        let ant = concat!("sk", "-ant-", "api03-abcdefghijklmnop-qrstuv");
        let oai = concat!("sk", "-proj", "0123456789abcdefXYZ");
        let slack = concat!("xo", "xb-", "123456789012-abcdefghij");
        let jwt = concat!(
            "ey",
            "JhbGciOiJIUzI1NiJ9.",
            "eyJzdWIiOiIxIn0.",
            "c2lnbmF0dXJl",
            "LXZhbHVl"
        );
        let db = concat!("hunter", "2pass");
        let stripe = concat!("rk", "_live_", "abc123");
        let cases = [
            (format!("aws s3 ls --profile x {aws}"), aws),
            (format!("git clone https://{gh}@github.com/x/y"), gh),
            (format!("echo {pat}"), pat),
            (format!("curl -d key={ant} x"), ant),
            (format!("openai --api {oai}"), oai),
            (format!("slack post {slack}"), slack),
            (
                "curl -H 'X: y' --oauth Bearer abc.def-ghi_jkl123 x".into(),
                "abc.def-ghi_jkl123",
            ),
            (format!("jwt {jwt}"), jwt),
            (format!("psql postgres://admin:{db}@db.local:5432/app"), db),
            (
                "GITHUB_TOKEN=plaintoken123 gh pr list".into(),
                "plaintoken123",
            ), // gitleaks:allow
            ("export MY_SECRET='s3cr3t value'".into(), "s3cr3t value"),
            ("DB_PASSWORD=\"pw-123-xyz\" ./run".into(), "pw-123-xyz"),
            (format!("STRIPE_KEY={stripe} node app"), stripe),
            ("mysql --password hunter3pw -u x".into(), "hunter3pw"),
            ("tool --password=hunter4pw".into(), "hunter4pw"),
            (
                "curl -H \"Authorization: Basic dXNlcjpwYXNz\" https://x".into(),
                "dXNlcjpwYXNz",
            ), // gitleaks:allow
            ("curl -u bob:bobspassword https://x".into(), "bobspassword"), // gitleaks:allow
            (
                "curl -H 'X-Api-Key: hdrkey123' https://x".into(),
                "hdrkey123",
            ), // gitleaks:allow
            (
                "curl -d '{\"token\": \"jsontok123\"}' https://x".into(),
                "jsontok123",
            ), // gitleaks:allow
        ];
        for (input, secret) in &cases {
            let got = redact(input);
            assert!(!got.contains(secret), "{input}: secret survived in {got}");
            assert!(got.contains(REDACTED), "{input}: no marker in {got}");
        }
        for benign in [
            "git status --short",
            "cd /tmp/demo && go test ./...",
            "grep -rn 'func main' scripts/",
            "curl -s https://example.com/api?page=2",
            "ls -la ~/.ssh",
            "docker run --rm -e MODE=dev image",
            "rg --sort path pattern",
        ] {
            assert_eq!(redact(benign), benign);
        }
    }

    #[test]
    fn ascii_word_boundary_like_go() {
        // RE2's \b is ASCII: é is not a word char, so a boundary sits before sk-.
        let input = concat!("é", "sk", "-abcdefghijklmnop1");
        assert_eq!(redact(input), "é[REDACTED]");
    }

    #[test]
    fn truncate_keeps_whole_chars() {
        assert_eq!(truncate("héllo", 2), "h");
        assert_eq!(truncate("héllo", 3), "hé");
        assert_eq!(truncate("abc", 10), "abc");
    }
}
