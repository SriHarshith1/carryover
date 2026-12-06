use carryover_clean::{KindSet, RedactKind, Redactor};

#[test]
fn redacts_secrets() {
    let r = Redactor::builtin();
    let gh = format!("ghp_{}", "a".repeat(36));
    for (input, kind) in [
        ("key sk-test0000000000000000000000 here", "api_key"),
        (gh.as_str(), "github_token"),
        ("AKIAABCDEFGHIJKLMNOP", "aws_key"),
        ("eyJhbGciOi.eyJzdWIiOi.c2lnbmF0dXJl", "jwt"),
        (
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----",
            "private_key",
        ),
    ] {
        let (out, hits) = r.redact(input, KindSet::Secrets);
        assert!(
            out.contains(&format!("[REDACTED:{kind}]")),
            "{input} -> {out}"
        );
        assert_eq!(hits.len(), 1, "{input}");
    }
}

#[test]
fn secrets_set_keeps_emails_all_set_redacts_them() {
    let r = Redactor::builtin();
    let t = "mail a.b@example.com or call +1 415 555 0132";
    let (out, hits) = r.redact(t, KindSet::Secrets);
    assert_eq!(out, t);
    assert!(hits.is_empty());
    let (out, hits) = r.redact(t, KindSet::All);
    assert_eq!(out, "mail [REDACTED:email] or call [REDACTED:phone]");
    assert_eq!(hits.len(), 2);
}

#[test]
fn does_not_redact_normal_text() {
    let r = Redactor::builtin();
    for input in [
        "2026-12-06T10:12:00Z",
        "version 1.85.0",
        "sk-learn is a library",
        "port 127.0.0.1:8080",
        "uuid c9c635f8-da12-4ed7-bd23-d5e628678188",
        "call +1 later",
        "deploy disk-utilization-monitoring-service now",
        "the risk-assessment-framework-v2 doc",
        "branch task-management-dashboard-app",
        "v1.2.3",
        "2026-12-06",
        "+5 points",
        "port 8080",
        "+3 tests passed",
    ] {
        let (out, hits) = r.redact(input, KindSet::All);
        assert_eq!(out, input);
        assert!(hits.is_empty(), "{input}");
    }
}

#[test]
fn custom_rule_is_a_secret() {
    let r = Redactor::builtin()
        .with_rule("ticket", r"TCK-\d{6}")
        .unwrap();
    let (out, hits) = r.redact("see TCK-123456 now", KindSet::Secrets);
    assert_eq!(out, "see [REDACTED:ticket] now");
    assert_eq!(hits.len(), 1);
    assert!(Redactor::builtin().with_rule("bad", "(").is_err());
}

#[test]
fn overlaps_are_not_double_redacted() {
    let r = Redactor::builtin().with_rule("all", r"sk-\S+@\S+").unwrap();
    let (out, hits) = r.redact(
        "x sk-test0000000000000000000000@example.com y",
        KindSet::All,
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(out.matches("[REDACTED").count(), 1);
}

#[test]
fn redacts_phone_formats() {
    let r = Redactor::builtin();
    for input in [
        "+91 98765 43210",
        "+91-98765-43210",
        "+919876543210",
        "+1 415 555 0199",
        "+44 20 7946 0958",
    ] {
        let (out, hits) = r.redact(&format!("call {input} now"), KindSet::All);
        assert_eq!(out, "call [REDACTED:phone] now", "{input}");
        assert_eq!(hits.len(), 1, "{input}");
    }
}

#[test]
fn private_key_without_end_is_redacted() {
    let t = "key:\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nQUJDREVGR0hJSktMTU5PUA==\n";
    let (out, hits) = Redactor::builtin().redact(t, KindSet::Secrets);
    assert!(
        !out.contains("b3BlbnNz") && !out.contains("QUJDREVG"),
        "{out}"
    );
    assert_eq!(hits[0].kind, RedactKind::PrivateKey);
}
