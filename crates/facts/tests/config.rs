use carryover_facts::{Config, ConfigError};

#[test]
fn missing_file_gives_defaults() {
    let d = tempfile::tempdir().unwrap();
    let c = Config::load(d.path()).unwrap();
    assert!(!c.facts.auto);
    assert_eq!(c.facts.model, None);
    assert_eq!(c.facts.url, "http://127.0.0.1:11434");
    assert_eq!(c.facts.num_ctx, 16384);
    assert_eq!(c.facts.chunk_chars, 24000);
    assert_eq!(c.facts.max_chunks, 6);
    assert_eq!(c.facts.timeout_secs, 300);
}

#[test]
fn reads_facts_table() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("config.toml"),
        "[facts]\nauto = true\nmodel = \"llama-test:3b\"\n",
    )
    .unwrap();
    let c = Config::load(d.path()).unwrap();
    assert!(c.facts.auto);
    assert_eq!(c.facts.model.as_deref(), Some("llama-test:3b"));
    assert_eq!(c.facts.max_chunks, 6);
}

#[test]
fn unknown_key_is_error() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("config.toml"), "[facts]\nautoo = true\n").unwrap();
    assert!(matches!(Config::load(d.path()), Err(ConfigError::Parse(_))));
}
