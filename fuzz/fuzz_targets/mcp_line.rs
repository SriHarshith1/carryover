#![no_main]
use std::sync::OnceLock;

static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let dir = DIR.get_or_init(|| tempfile::tempdir().expect("tempdir"));
    let st = carryover_store::Store::open(dir.path()).expect("store");
    let g = carryover_gate::Gate::new(&st, carryover_clean::Redactor::builtin());
    let mut srv = carryover_mcp::Server::default();
    let _ = srv.handle(&g, &String::from_utf8_lossy(data));
});
