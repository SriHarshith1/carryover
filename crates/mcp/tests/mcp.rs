use carryover_clean::Redactor;
use carryover_format::{Role, Session, SessionId, SessionStatus, Turn};
use carryover_gate::{Gate, PackOptions};
use carryover_mcp::{Server, serve};
use carryover_store::Store;
use jiff::Timestamp;
use serde_json::{Value, json};

fn store() -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let mut st = Store::open(&d.path().join("home")).unwrap();
    let s = Session {
        id: SessionId::new("cc", "aaa"),
        app: "claude-code".into(),
        title: Some("secret title words".into()),
        started: Timestamp::from_second(1_764_900_000).unwrap(),
        ended: Timestamp::from_second(1_764_900_100).unwrap(),
        folder: None,
        git_branch: None,
        models: vec![],
        turns: 1,
        private: false,
        status: SessionStatus::Ok,
        source_hash: "h".into(),
        leaf: None,
    };
    let t = Turn {
        session: s.id.clone(),
        id: "t1".into(),
        parent: None,
        role: Role::User,
        model: None,
        ts: s.started,
        text: "zebra turntext here".into(),
        sidechain: false,
    };
    st.upsert_session(&s, &[t], 2).unwrap();
    (d, st)
}

fn call(srv: &mut Server, g: &Gate, msg: Value) -> Value {
    srv.handle(g, &msg.to_string()).expect("a reply")
}

fn tool(srv: &mut Server, g: &Gate, name: &str, args: Value) -> (String, bool) {
    let r = call(
        srv,
        g,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    let res = &r["result"];
    (
        res["content"][0]["text"].as_str().unwrap().to_string(),
        res["isError"].as_bool().unwrap(),
    )
}

fn init(srv: &mut Server, g: &Gate, version: &str) -> Value {
    call(
        srv,
        g,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":version,"capabilities":{},"clientInfo":{"name":"gemini-cli","version":"1"}}}),
    )
}

#[test]
fn initialize_echoes_known_version() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    let r = init(&mut srv, &g, "2025-06-18");
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r["result"]["serverInfo"]["name"], "carryover");
    assert!(r["result"]["capabilities"]["tools"].is_object());
}

#[test]
fn initialize_unknown_version_gets_latest() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let r = init(&mut Server::default(), &g, "1999-01-01");
    assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn notification_gets_no_reply() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    assert!(
        srv.handle(
            &g,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none()
    );
}

#[test]
fn ping_and_unknown_method() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    let r = call(
        &mut srv,
        &g,
        json!({"jsonrpc":"2.0","id":"p","method":"ping"}),
    );
    assert_eq!(r["result"], json!({}));
    assert_eq!(r["id"], "p");
    let r = call(
        &mut srv,
        &g,
        json!({"jsonrpc":"2.0","id":2,"method":"nope"}),
    );
    assert_eq!(r["error"]["code"], -32601);
}

#[test]
fn tools_list_has_two_tools() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let r = call(
        &mut Server::default(),
        &g,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
    );
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["request_context", "get_approved"]);
    assert_eq!(
        tools[0]["inputSchema"]["required"],
        json!(["query", "reason"])
    );
    assert_eq!(tools[1]["inputSchema"]["required"], json!(["request_id"]));
}

#[test]
fn request_context_text_has_no_store_data() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    init(&mut srv, &g, "2025-06-18");
    let (text, err) = tool(
        &mut srv,
        &g,
        "request_context",
        json!({"query":"zebra","reason":"ctx"}),
    );
    assert!(!err);
    let (first, rest) = text.split_once('\n').unwrap();
    let id = first.strip_prefix("pending r_").unwrap();
    assert!(
        id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "{first}"
    );
    assert_eq!(
        rest,
        "The user must approve this request in the Carryover UI (run: carryover ui). Call get_approved with this request_id in about a minute."
    );
    for w in ["secret", "title words", "zebra", "turntext", "cc:aaa"] {
        assert!(!text.contains(w), "{w}");
    }
    let r = st.request(&format!("r_{id}")).unwrap().unwrap();
    assert_eq!(r.client, "gemini-cli");
}

#[test]
fn get_approved_pending_then_text() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    let (text, _) = tool(
        &mut srv,
        &g,
        "request_context",
        json!({"query":"zebra","reason":"ctx"}),
    );
    let rid = text
        .lines()
        .next()
        .unwrap()
        .trim_start_matches("pending ")
        .to_string();
    let (t, err) = tool(&mut srv, &g, "get_approved", json!({"request_id": rid}));
    assert_eq!((t.as_str(), err), ("pending", false));
    let ids = [SessionId::new("cc", "aaa")];
    let p = g.preview(&ids, PackOptions::default()).unwrap();
    g.approve(&rid, &ids, PackOptions::default(), &p.hash)
        .unwrap();
    let (t, err) = tool(&mut srv, &g, "get_approved", json!({"request_id": rid}));
    assert!(!err);
    assert_eq!(t, p.text);
}

#[test]
fn bad_json_is_parse_error() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let r = Server::default().handle(&g, "{not json").unwrap();
    assert_eq!(r["error"]["code"], -32700);
    assert!(r["id"].is_null());
}

#[test]
fn oversized_line_is_refused() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let line = format!("{{\"x\":\"{}\"}}", "a".repeat(1 << 20));
    let r = Server::default().handle(&g, &line).unwrap();
    assert_eq!(r["error"]["code"], -32600);
}

#[test]
fn unknown_tool_is_invalid_params() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    let r = call(
        &mut srv,
        &g,
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_everything","arguments":{}}}),
    );
    assert_eq!(r["error"]["code"], -32602);
    let r = call(
        &mut srv,
        &g,
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"request_context","arguments":{"query":1}}}),
    );
    assert_eq!(r["error"]["code"], -32602);
}

#[test]
fn too_many_pending_is_tool_error() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    for _ in 0..5 {
        tool(
            &mut srv,
            &g,
            "request_context",
            json!({"query":"zebra","reason":"r"}),
        );
    }
    let (t, err) = tool(
        &mut srv,
        &g,
        "request_context",
        json!({"query":"zebra","reason":"r"}),
    );
    assert!(err, "{t}");
    assert!(!t.contains("zebra"));
}

#[test]
fn serve_round_trip() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
    ]
    .iter()
    .map(|v| v.to_string() + "\n")
    .collect::<String>()
        + &format!("{}\n", "b".repeat((1 << 20) + 10))
        + "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"ping\"}\n";
    let mut out = Vec::new();
    serve(std::io::Cursor::new(input), &mut out, &g).unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let ids: Vec<Value> = lines.iter().map(|l| l["id"].clone()).collect();
    assert_eq!(ids, [json!(1), json!(2), json!(3), Value::Null, json!(4)]);
    assert_eq!(lines[3]["error"]["code"], -32600);
}

#[test]
fn second_initialize_does_not_rename() {
    let (_d, st) = store();
    let g = Gate::new(&st, Redactor::builtin());
    let mut srv = Server::default();
    for name in ["a", "b"] {
        call(
            &mut srv,
            &g,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":name,"version":"1"}}}),
        );
    }
    let (text, _) = tool(
        &mut srv,
        &g,
        "request_context",
        json!({"query":"zebra","reason":"ctx"}),
    );
    let rid = text.lines().next().unwrap().trim_start_matches("pending ");
    assert_eq!(st.request(rid).unwrap().unwrap().client, "a");
}
