//! The only network code in carryover: HTTP/1.1 to a loopback literal.
//! No DNS, no TLS, no redirects, no proxy, no environment variables.

use crate::LlmError;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// Largest response body we read.
pub const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_HEAD: usize = 64 * 1024;

/// Accept exactly `http://127.0.0.1:<port>` or `http://[::1]:<port>`, with an
/// optional trailing `/`.
pub fn parse_loopback(url: &str) -> Result<SocketAddr, LlmError> {
    let bad = || LlmError::BadUrl(url.to_string());
    let rest = url.strip_prefix("http://").ok_or_else(bad)?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.contains(['/', '?', '#', '@']) {
        return Err(bad());
    }
    let addr: SocketAddr = rest.parse().map_err(|_| bad())?;
    let ok = match addr.ip() {
        IpAddr::V4(v) => v == Ipv4Addr::LOCALHOST,
        IpAddr::V6(v) => v == Ipv6Addr::LOCALHOST,
    };
    if !ok || addr.port() == 0 {
        return Err(bad());
    }
    Ok(addr)
}

fn io_err(e: std::io::Error) -> LlmError {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => LlmError::Timeout,
        _ => LlmError::Unreachable,
    }
}

/// One request, `Connection: close`. Returns the status and the decoded body.
/// Any status is returned as is: a redirect is never followed.
pub fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, Vec<u8>), LlmError> {
    if !addr.ip().is_loopback() {
        return Err(LlmError::BadUrl(addr.to_string()));
    }
    let mut s = TcpStream::connect_timeout(&addr, timeout).map_err(|_| LlmError::Unreachable)?;
    let peer = s.peer_addr().map_err(|_| LlmError::Unreachable)?;
    if !peer.ip().is_loopback() {
        return Err(LlmError::Protocol("not_loopback"));
    }
    s.set_read_timeout(Some(timeout)).map_err(io_err)?;
    s.set_write_timeout(Some(timeout)).map_err(io_err)?;
    let body = body.unwrap_or_default();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).map_err(io_err)?;
    s.write_all(body).map_err(io_err)?;
    let mut r = Deadline {
        s,
        until: std::time::Instant::now() + timeout,
    };
    read_response(&mut r)
}

/// `timeout` bounds the whole answer, not each read: a server that sends
/// one byte at a time cannot hold the facts lock forever.
struct Deadline {
    s: TcpStream,
    until: std::time::Instant,
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self
            .until
            .saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.s.set_read_timeout(Some(left))?;
        self.s.read(buf)
    }
}

/// Parse a whole HTTP answer from memory. For the fuzz targets.
#[doc(hidden)]
pub fn parse_response(mut bytes: &[u8]) -> Result<(u16, Vec<u8>), LlmError> {
    read_response(&mut bytes)
}

fn read_response(s: &mut impl Read) -> Result<(u16, Vec<u8>), LlmError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let head_end = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Err(LlmError::Protocol("bad_head"));
        }
        let n = s.read(&mut chunk).map_err(io_err)?;
        if n == 0 {
            return Err(LlmError::Protocol("bad_head"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| LlmError::Protocol("bad_head"))?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or(LlmError::Protocol("bad_head"))?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "content-length" {
            length = Some(v.parse().map_err(|_| LlmError::Protocol("bad_head"))?);
        } else if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    if length.is_some_and(|n| n > MAX_BODY) {
        return Err(LlmError::Protocol("too_large"));
    }
    let mut rest = buf.split_off(head_end + 4);
    // Read to EOF (Connection: close), with the size cap.
    loop {
        if length.is_some_and(|n| rest.len() >= n) {
            break;
        }
        if rest.len() > MAX_BODY + MAX_HEAD {
            return Err(LlmError::Protocol("too_large"));
        }
        let n = s.read(&mut chunk).map_err(io_err)?;
        if n == 0 {
            break;
        }
        rest.extend_from_slice(&chunk[..n]);
    }
    let body = if chunked {
        dechunk(&rest)?
    } else if let Some(n) = length {
        if rest.len() < n {
            return Err(LlmError::Protocol("short_body"));
        }
        rest.truncate(n);
        rest
    } else {
        rest
    };
    if body.len() > MAX_BODY {
        return Err(LlmError::Protocol("too_large"));
    }
    Ok((status, body))
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn dechunk(mut b: &[u8]) -> Result<Vec<u8>, LlmError> {
    let bad = LlmError::Protocol("bad_chunk");
    let mut out = Vec::new();
    loop {
        let i = find(b, b"\r\n").ok_or(LlmError::Protocol("bad_chunk"))?;
        let line = std::str::from_utf8(&b[..i]).map_err(|_| LlmError::Protocol("bad_chunk"))?;
        let hex = line.split(';').next().unwrap_or("").trim();
        let n = usize::from_str_radix(hex, 16).map_err(|_| LlmError::Protocol("bad_chunk"))?;
        b = &b[i + 2..];
        if n == 0 {
            return Ok(out);
        }
        let end = n.checked_add(2).ok_or(LlmError::Protocol("bad_chunk"))?;
        if n > MAX_BODY - out.len() || b.len() < end || &b[n..end] != b"\r\n" {
            return Err(bad);
        }
        out.extend_from_slice(&b[..n]);
        b = &b[end..];
    }
}
