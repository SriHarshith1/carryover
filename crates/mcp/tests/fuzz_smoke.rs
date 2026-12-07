//! Fuzz smoke: random JSON-RPC lines must never panic the MCP server.

/// Random inputs for the fuzz smoke test: no extra dependency.
struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// Mostly JSON/HTTP-like bytes, mixed with mutated seeds and raw bytes.
    fn bytes(&mut self, seeds: &[&[u8]]) -> Vec<u8> {
        const ALPHA: &[u8] =
            b"{}[]\":,\\ \r\n0123456789abcdef user assistant type uuid text HTTP/1.1 chunked \xff\x00";
        let mut out = if self.next().is_multiple_of(2) && !seeds.is_empty() {
            seeds[(self.next() as usize) % seeds.len()].to_vec()
        } else {
            Vec::new()
        };
        let n = (self.next() % 300) as usize;
        for _ in 0..n {
            let r = self.next();
            match r % 4 {
                0 if !out.is_empty() => {
                    let i = (r as usize >> 8) % out.len();
                    out[i] = (r >> 16) as u8;
                }
                1 => out.push((r >> 8) as u8),
                _ => out.push(ALPHA[(r as usize >> 8) % ALPHA.len()]),
            }
        }
        out
    }
}

const RUNS: usize = 20_000;

#[test]
fn mcp_line_handler_never_panics() {
    let dir = tempfile::tempdir().unwrap();
    let st = carryover_store::Store::open(dir.path()).unwrap();
    let g = carryover_gate::Gate::new(&st, carryover_clean::Redactor::builtin());
    let seeds: Vec<&[u8]> = vec![
        br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"x"}}}"#,
        br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_approved","arguments":{"request_id":"r_1"}}}"#,
        br#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    ];
    let mut gen_ = Gen(0x6A09_E667_F3BC_C909);
    for _ in 0..RUNS / 4 {
        let mut srv = carryover_mcp::Server::default();
        let input = gen_.bytes(&seeds);
        let _ = srv.handle(&g, &String::from_utf8_lossy(&input));
    }
}
