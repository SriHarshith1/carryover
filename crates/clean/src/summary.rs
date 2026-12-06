//! One-line summaries of tool calls and tool errors.

use crate::redact::{KindSet, Redactor};

const MAX: usize = 80;

fn cut(s: &str) -> String {
    if s.chars().count() <= MAX {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(MAX).collect();
        t.push('…');
        t
    }
}

/// Redact first, then cut, so a cut never leaves part of a secret.
fn safe(s: &str, r: &Redactor) -> String {
    cut(&r.redact(s, KindSet::Secrets).0)
}

pub fn tool_use(name: &str, input: &serde_json::Value, r: &Redactor) -> String {
    let named = match name {
        "Bash" => input.get("command"),
        "Read" | "Edit" | "Write" => input.get("file_path"),
        _ => None,
    };
    let arg = named
        .and_then(|v| v.as_str())
        .or_else(|| {
            input
                .as_object()
                .and_then(|o| o.values().find_map(|v| v.as_str()))
        })
        .filter(|s| !s.is_empty());
    match arg {
        Some(a) => format!("ran `{name}`: `{}`", safe(a, r)),
        None => format!("ran `{name}`"),
    }
}

pub fn tool_error(text: &str, r: &Redactor) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    format!("tool error: {}", safe(first, r))
}
