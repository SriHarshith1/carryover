#![no_main]
use std::sync::OnceLock;

static R: OnceLock<carryover_clean::Redactor> = OnceLock::new();

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let r = R.get_or_init(carryover_clean::Redactor::builtin);
    let _ = r.redact(&String::from_utf8_lossy(data), carryover_clean::KindSet::All);
});
