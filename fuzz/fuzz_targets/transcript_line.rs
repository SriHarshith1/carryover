#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = carryover_adapters::parse_transcript_bytes(data);
});
