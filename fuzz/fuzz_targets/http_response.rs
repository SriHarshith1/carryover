#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = carryover_facts::http::parse_response(data);
});
