use carryover_facts::LlmError;
use carryover_facts::http::{parse_loopback, request};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Answers every connection with `resp`, counts connections.
fn serve(resp: Vec<u8>) -> (SocketAddr, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let n = Arc::new(AtomicUsize::new(0));
    let n2 = n.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            n2.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(&resp);
        }
    });
    (addr, n)
}

const T: Duration = Duration::from_secs(5);

#[test]
fn accepts_only_loopback_literals() {
    assert!(parse_loopback("http://127.0.0.1:11434").is_ok());
    assert!(parse_loopback("http://[::1]:11434/").is_ok());
    for bad in [
        "http://localhost:11434",
        "http://0.0.0.0:11434",
        "http://127.0.0.2:11434",
        "http://192.168.1.5:11434",
        "https://127.0.0.1:11434",
        "http://u@127.0.0.1:11434",
        "http://127.0.0.1:11434/api",
        "http://127.0.0.1",
        "http://127.0.0.1:11434?x=1",
    ] {
        assert!(
            matches!(parse_loopback(bad), Err(LlmError::BadUrl(_))),
            "{bad} must be refused"
        );
    }
}

#[test]
fn decodes_chunked_body() {
    let (addr, _) = serve(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n".to_vec(),
    );
    let (code, body) = request(addr, "GET", "/api/version", None, T).unwrap();
    assert_eq!(code, 200);
    assert_eq!(body, b"hello");
}

#[test]
fn reads_content_length_body() {
    let (addr, _) = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_vec());
    let (code, body) = request(addr, "POST", "/api/chat", Some(b"{}"), T).unwrap();
    assert_eq!((code, body.as_slice()), (200, b"{}".as_slice()));
}

#[test]
fn rejects_oversized_body() {
    let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 9000000\r\n\r\n".to_vec();
    resp.extend(std::iter::repeat_n(b'a', 9_000_000));
    let (addr, _) = serve(resp);
    assert!(matches!(
        request(addr, "GET", "/", None, T),
        Err(LlmError::Protocol("too_large"))
    ));
}

#[test]
fn does_not_follow_redirect() {
    let (addr, n) = serve(
        b"HTTP/1.1 302 Found\r\nLocation: http://example.com/\r\nContent-Length: 0\r\n\r\n"
            .to_vec(),
    );
    let (code, _) = request(addr, "GET", "/", None, T).unwrap();
    assert_eq!(code, 302);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

#[test]
fn hostile_chunk_size_is_an_error_not_a_panic() {
    let (addr, _) = serve(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\nffffffffffffffff\r\nab"
            .to_vec(),
    );
    assert!(matches!(
        request(addr, "GET", "/", None, T),
        Err(LlmError::Protocol("bad_chunk"))
    ));
}

#[test]
fn chunk_without_crlf_is_an_error() {
    let (addr, _) = serve(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloXX0\r\n\r\n".to_vec(),
    );
    assert!(matches!(
        request(addr, "GET", "/", None, T),
        Err(LlmError::Protocol("bad_chunk"))
    ));
}

#[test]
fn slow_drip_hits_total_deadline() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nX: ");
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(200));
                if s.write_all(b"a").is_err() {
                    return;
                }
            }
        }
    });
    let start = std::time::Instant::now();
    let r = request(addr, "GET", "/", None, Duration::from_secs(1));
    assert!(matches!(r, Err(LlmError::Timeout)), "{r:?}");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}
