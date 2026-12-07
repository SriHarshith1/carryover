//! Fuzz smoke: random text must never panic the redactor.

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
fn redactor_never_panics() {
    let r = carryover_clean::Redactor::builtin();
    let seeds: Vec<&[u8]> = vec![
        b"mail me at a@b.co or +1 415 555 0100",
        b"sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        b"-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n",
    ];
    let mut g = Gen(0xD1B5_4A32_D192_ED03);
    for _ in 0..RUNS {
        let input = g.bytes(&seeds);
        let text = String::from_utf8_lossy(&input);
        let _ = r.redact(&text, carryover_clean::KindSet::All);
    }
}
