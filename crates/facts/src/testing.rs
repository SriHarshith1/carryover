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

/// An `LlmClient` that plays a script. `check` fails once with `check_err`
/// if it is set; `complete` pops the next scripted result.
pub struct ScriptedLlm {
    check_err: Mutex<Option<crate::LlmError>>,
    replies: Mutex<std::collections::VecDeque<Result<String, crate::LlmError>>>,
    calls: std::sync::atomic::AtomicUsize,
    prompts: Mutex<Vec<String>>,
    by_prompt: Option<Reply>,
}

type Reply = Box<dyn Fn(&str) -> String + Send + Sync>;

impl ScriptedLlm {
    /// Answer each prompt with `f(user text)`.
    pub fn by_prompt(f: impl Fn(&str) -> String + Send + Sync + 'static) -> ScriptedLlm {
        let mut s = ScriptedLlm::new(vec![]);
        s.by_prompt = Some(Box::new(f));
        s
    }

    pub fn new(replies: Vec<Result<String, crate::LlmError>>) -> ScriptedLlm {
        ScriptedLlm {
            check_err: Mutex::new(None),
            replies: Mutex::new(replies.into()),
            calls: Default::default(),
            prompts: Mutex::new(Vec::new()),
            by_prompt: None,
        }
    }

    pub fn ok(replies: &[&str]) -> ScriptedLlm {
        ScriptedLlm::new(replies.iter().map(|r| Ok(r.to_string())).collect())
    }

    pub fn down(err: crate::LlmError) -> ScriptedLlm {
        let s = ScriptedLlm::new(vec![]);
        *s.check_err.lock().expect("lock") = Some(err);
        s
    }

    /// The user text of every prompt so far.
    pub fn prompts(&self) -> Vec<String> {
        self.prompts.lock().expect("lock").clone()
    }

    /// Number of `complete` calls so far.
    pub fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl crate::LlmClient for ScriptedLlm {
    fn check(&self) -> Result<(), crate::LlmError> {
        match self.check_err.lock().expect("lock").take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn complete(&self, p: &crate::Prompt) -> Result<String, crate::LlmError> {
        self.prompts.lock().expect("lock").push(p.user.clone());
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(f) = &self.by_prompt {
            return Ok(f(&p.user));
        }
        self.replies
            .lock()
            .expect("lock")
            .pop_front()
            .unwrap_or(Err(crate::LlmError::Protocol("script_empty")))
    }
}
