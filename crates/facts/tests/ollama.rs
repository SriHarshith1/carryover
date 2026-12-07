use carryover_facts::testing::FakeOllama;
use carryover_facts::{FactsConfig, LlmClient, LlmError, OllamaClient, Prompt};
use std::net::TcpListener;

fn cfg(url: &str, model: &str) -> FactsConfig {
    FactsConfig {
        url: url.to_string(),
        model: Some(model.to_string()),
        ..FactsConfig::default()
    }
}

fn version() -> (&'static str, u16, String) {
    ("/api/version", 200, r#"{"version":"0.40.18"}"#.to_string())
}

fn local_show() -> (&'static str, u16, String) {
    (
        "/api/show",
        200,
        r#"{"modelfile":"","details":{"family":"llama"}}"#.to_string(),
    )
}

#[test]
fn refuses_cloud_model_by_name() {
    for m in ["minimax-m3:cloud", "gpt-oss:120b-cloud"] {
        assert!(matches!(
            OllamaClient::new(&cfg("http://127.0.0.1:11434", m)),
            Err(LlmError::CloudModel(_))
        ));
    }
}

#[test]
fn no_model_is_reported() {
    let c = FactsConfig::default();
    assert!(matches!(OllamaClient::new(&c), Err(LlmError::NoModel)));
}

#[test]
fn remote_url_is_bad_url() {
    assert!(matches!(
        OllamaClient::new(&cfg("http://192.168.1.5:11434", "llama-test:3b")),
        Err(LlmError::BadUrl(_))
    ));
}

#[test]
fn refuses_remote_model_from_show() {
    let f = FakeOllama::start(vec![
        version(),
        (
            "/api/show",
            200,
            r#"{"remote_host":"https://ollama.com:443","remote_model":"x"}"#.to_string(),
        ),
    ]);
    let c = OllamaClient::new(&cfg(&f.url, "llama-test:3b")).unwrap();
    assert!(matches!(c.check(), Err(LlmError::CloudModel(_))));
    assert!(
        f.requests
            .lock()
            .unwrap()
            .iter()
            .all(|(p, _)| p != "/api/chat")
    );
}

#[test]
fn missing_model_is_reported() {
    let f = FakeOllama::start(vec![
        version(),
        ("/api/show", 404, r#"{"error":"not found"}"#.to_string()),
    ]);
    let c = OllamaClient::new(&cfg(&f.url, "llama-test:3b")).unwrap();
    assert!(matches!(c.check(), Err(LlmError::ModelMissing(m)) if m == "llama-test:3b"));
}

#[test]
fn local_model_passes_check() {
    let f = FakeOllama::start(vec![version(), local_show()]);
    let c = OllamaClient::new(&cfg(&f.url, "llama-test:3b")).unwrap();
    c.check().unwrap();
}

#[test]
fn down_is_unreachable() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let c = OllamaClient::new(&cfg(&format!("http://127.0.0.1:{port}"), "llama-test:3b")).unwrap();
    assert!(matches!(c.check(), Err(LlmError::Unreachable)));
}

#[test]
fn complete_sends_schema_and_returns_content() {
    let f = FakeOllama::start(vec![(
        "/api/chat",
        200,
        FakeOllama::chat_reply(r#"{"facts":[]}"#),
    )]);
    let c = OllamaClient::new(&cfg(&f.url, "llama-test:3b")).unwrap();
    let schema = serde_json::json!({"type": "object"});
    let p = Prompt {
        system: "sys".into(),
        user: "usr".into(),
        schema: schema.clone(),
    };
    assert_eq!(c.complete(&p).unwrap(), r#"{"facts":[]}"#);
    let reqs = f.requests.lock().unwrap();
    let (path, body) = &reqs[0];
    assert_eq!(path, "/api/chat");
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["model"], "llama-test:3b");
    assert_eq!(v["stream"], false);
    assert_eq!(v["options"]["temperature"], 0);
    assert_eq!(v["options"]["num_ctx"], 16384);
    assert_eq!(v["format"], schema);
    assert_eq!(v["messages"].as_array().unwrap().len(), 2);
    assert_eq!(v["messages"][0]["role"], "system");
}

#[test]
fn chat_error_status_is_http_error() {
    let f = FakeOllama::start(vec![("/api/chat", 500, "{}".to_string())]);
    let c = OllamaClient::new(&cfg(&f.url, "llama-test:3b")).unwrap();
    let p = Prompt {
        system: String::new(),
        user: String::new(),
        schema: serde_json::json!({}),
    };
    assert!(matches!(c.complete(&p), Err(LlmError::Http(500))));
}

#[test]
fn cloud_name_any_case() {
    assert!(carryover_facts::is_cloud_name("Foo:CLOUD"));
    assert!(carryover_facts::is_cloud_name("bar-Cloud"));
    assert!(!carryover_facts::is_cloud_name("llama3:8b"));
}
