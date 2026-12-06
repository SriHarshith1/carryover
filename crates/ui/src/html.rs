//! Hand-written HTML. Every value from the store goes through `esc`.

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Escape a value for a URL path or query part.
pub fn url(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>{} · Carryover</title><link rel=\"stylesheet\" href=\"/static/style.css\"></head><body>\
<header><strong>Carryover</strong><a href=\"/requests\">Requests</a><a href=\"/sessions\">Sessions</a>\
<a href=\"/export\">Export</a><a href=\"/facts\">Facts</a><a href=\"/audit\">Audit</a>\
<span class=\"muted\">local only · 127.0.0.1</span></header><main>{}</main></body></html>",
        esc(title),
        body
    )
}

pub fn csrf_field(csrf: &str) -> String {
    format!(
        "<input type=\"hidden\" name=\"csrf\" value=\"{}\">",
        esc(csrf)
    )
}

pub fn notice(text: &str, error: bool) -> String {
    format!(
        "<div class=\"notice{}\">{}</div>",
        if error { " error" } else { "" },
        esc(text)
    )
}
