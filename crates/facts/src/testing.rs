//! Test doubles (feature `test-support`). Never used by the binary.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// A fake Ollama on `127.0.0.1:0`. Serves the replies in order, one per
/// connection, and records `(path, body)` of each request.
pub struct FakeOllama {
    pub url: String,
    pub requests: Arc<Mutex<Vec<(String, String)>>>,
}

impl FakeOllama {
    pub fn start(replies: Vec<(&'static str, u16, String)>) -> FakeOllama {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", l.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let rec = requests.clone();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let (path, body) = read_request(&mut s);
                rec.lock().expect("lock").push((path.clone(), body));
                let (code, out) = match replies.next() {
                    Some((p, code, out)) if p == path => (code, out),
                    _ => (500, r#"{"error":"unexpected request"}"#.to_string()),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                    out.len()
                );
            }
        });
        FakeOllama { url, requests }
    }

    /// A non-streaming `/api/chat` answer whose message content is `content`.
    pub fn chat_reply(content: &str) -> String {
        serde_json::json!({
            "model": "fake",
            "message": { "role": "assistant", "content": content },
            "done": true
        })
        .to_string()
    }
}

fn read_request(s: &mut std::net::TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => return (String::new(), String::new()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let path = head.split(' ').nth(1).unwrap_or("").to_string();
    let len: usize = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    (path, String::from_utf8_lossy(&body).to_string())
}
