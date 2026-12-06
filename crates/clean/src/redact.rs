//! Secret and personal-data redaction.

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedactKind {
    ApiKey,
    GithubToken,
    AwsKey,
    Jwt,
    PrivateKey,
    Email,
    Phone,
    /// A user rule. The string is the rule name.
    Custom(String),
}

impl RedactKind {
    /// Name used in the replacement text: `[REDACTED:<name>]`.
    pub fn name(&self) -> &str {
        match self {
            RedactKind::ApiKey => "api_key",
            RedactKind::GithubToken => "github_token",
            RedactKind::AwsKey => "aws_key",
            RedactKind::Jwt => "jwt",
            RedactKind::PrivateKey => "private_key",
            RedactKind::Email => "email",
            RedactKind::Phone => "phone",
            RedactKind::Custom(n) => n,
        }
    }

    fn is_secret(&self) -> bool {
        !matches!(self, RedactKind::Email | RedactKind::Phone)
    }
}

/// Byte range of one redaction in the original text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub kind: RedactKind,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindSet {
    /// Api keys, tokens, private keys and user rules.
    Secrets,
    /// `Secrets` plus email and phone.
    All,
}

#[derive(Debug, Clone)]
pub struct Redactor {
    rules: Vec<(RedactKind, Regex)>,
}

impl Redactor {
    pub fn builtin() -> Redactor {
        let table = [
            (RedactKind::ApiKey, r"\bsk-[A-Za-z0-9_-]{20,}"),
            (RedactKind::GithubToken, r"\bgh[pousr]_[A-Za-z0-9]{36}\b"),
            (RedactKind::AwsKey, r"\bAKIA[0-9A-Z]{16}\b"),
            (
                RedactKind::Jwt,
                r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+",
            ),
            (
                RedactKind::PrivateKey,
                // The END line is optional: a cut key still loses its base64 body.
                r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----(?:.*?-----END [A-Z ]*PRIVATE KEY-----|[A-Za-z0-9+/=\r\n]*)",
            ),
            (
                RedactKind::Email,
                r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}",
            ),
            (
                RedactKind::Phone,
                // `+`, country code, then digit groups split by one space or `-`.
                r"\+\d{1,3}(?:[ -]?\d{2,5}){1,5}",
            ),
        ];
        Redactor {
            rules: table
                .into_iter()
                .map(|(k, p)| (k, Regex::new(p).expect("built-in pattern is valid")))
                .collect(),
        }
    }

    /// Add a user rule. It counts as a secret and renders `[REDACTED:<name>]`.
    pub fn with_rule(mut self, name: &str, pattern: &str) -> Result<Redactor, regex::Error> {
        self.rules
            .push((RedactKind::Custom(name.to_string()), Regex::new(pattern)?));
        Ok(self)
    }

    /// Replace every match with `[REDACTED:<kind>]`. Overlapping matches: the
    /// leftmost wins (longer first on a tie). Hits refer to the input text.
    pub fn redact(&self, text: &str, kinds: KindSet) -> (String, Vec<Hit>) {
        let mut found: Vec<Hit> = Vec::new();
        for (kind, re) in &self.rules {
            if kinds == KindSet::Secrets && !kind.is_secret() {
                continue;
            }
            for m in re.find_iter(text) {
                if *kind == RedactKind::Phone
                    && !(9..=15).contains(&m.as_str().chars().filter(char::is_ascii_digit).count())
                {
                    continue;
                }
                found.push(Hit {
                    kind: kind.clone(),
                    start: m.start(),
                    end: m.end(),
                });
            }
        }
        found.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        let mut hits: Vec<Hit> = Vec::new();
        for h in found {
            if hits.last().is_none_or(|l| h.start >= l.end) {
                hits.push(h);
            }
        }
        let mut out = String::with_capacity(text.len());
        let mut pos = 0;
        for h in &hits {
            out.push_str(&text[pos..h.start]);
            out.push_str(&format!("[REDACTED:{}]", h.kind.name()));
            pos = h.end;
        }
        out.push_str(&text[pos..]);
        (out, hits)
    }
}
