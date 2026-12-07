mod common;

use carryover_clean::Redactor;
use carryover_format::{Fact, FactStatus, SourceRef};
use carryover_gate::{MAX_PACK_CHARS, PackOptions, render};
use common::{chain, id, session, ts};

fn fact(text: &str, session: &str, turn: &str) -> Fact {
    Fact {
        id: "f1".into(),
        text: text.into(),
        kind: "preference".into(),
        status: FactStatus::Active,
        supersedes: None,
        source: SourceRef {
            session: id(session),
            turn: turn.into(),
        },
        created: ts(0),
    }
}

#[test]
fn pack_two_sessions_with_facts() {
    let a = session("aaa", Some("circuit board agent"), 3);
    let b = session("bbb", Some("second"), 2);
    let items = vec![
        (a.clone(), chain(&a, &["hello", "hi", "ran `Bash`: ls"])),
        (b.clone(), chain(&b, &["more", "sure"])),
    ];
    let p = render(
        &items,
        &[fact("Prefers short replies", "aaa", "t1")],
        PackOptions::default(),
        &Redactor::builtin(),
    );
    insta::assert_snapshot!(p.text);
    assert!(p.hash.starts_with("sha256:"));
    assert_eq!(p.omitted_turns, 0);
}

#[test]
fn pack_untitled_no_folder() {
    let mut a = session("aaa", None, 1);
    a.folder = None;
    a.models.clear();
    let items = vec![(a.clone(), chain(&a, &["only"]))];
    let p = render(&items, &[], PackOptions::default(), &Redactor::builtin());
    insta::assert_snapshot!(p.text);
}

#[test]
fn pack_sidechain_included() {
    let a = session("aaa", Some("main"), 3);
    let mut turns = chain(&a, &["ask", "answer"]);
    let mut side = chain(&a, &["sub ask"]);
    side[0].id = "s1".into();
    side[0].parent = None;
    side[0].sidechain = true;
    side[0].ts = ts(50);
    turns.extend(side);
    let items = vec![(a.clone(), turns)];
    let off = render(&items, &[], PackOptions::default(), &Redactor::builtin());
    assert!(!off.text.contains("sub ask"));
    let on = render(
        &items,
        &[],
        PackOptions {
            include_sidechain: true,
        },
        &Redactor::builtin(),
    );
    insta::assert_snapshot!(on.text);
}

#[test]
fn pack_redacts_email_and_phone() {
    let a = session("aaa", Some("mail me@example.com"), 1);
    let items = vec![(
        a.clone(),
        chain(&a, &["call +91 98765 43210 or me@example.com"]),
    )];
    let p = render(&items, &[], PackOptions::default(), &Redactor::builtin());
    assert!(
        p.text.contains("[REDACTED:email]") && p.text.contains("[REDACTED:phone]"),
        "{}",
        p.text
    );
    assert!(!p.text.contains("example.com") && !p.text.contains("98765"));
    assert_eq!(p.redactions, 3);
}

#[test]
fn pack_truncates_oldest_turns() {
    let big = "x".repeat(MAX_PACK_CHARS / 30);
    let mut items = Vec::new();
    for sid in ["aaa", "bbb", "ccc"] {
        let s = session(sid, Some(sid), 20);
        let texts: Vec<String> = (0..20).map(|i| format!("{sid}-turn{i} {big}")).collect();
        let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        items.push((s.clone(), chain(&s, &refs)));
    }
    let p = render(&items, &[], PackOptions::default(), &Redactor::builtin());
    assert!(
        p.text.chars().count() <= MAX_PACK_CHARS + 2_000,
        "{}",
        p.text.len()
    );
    assert_eq!(p.text.matches("earlier turns omitted]").count(), 3);
    for sid in ["aaa", "bbb", "ccc"] {
        assert!(p.text.contains(&format!("{sid}-turn19 ")));
        assert!(!p.text.contains(&format!("{sid}-turn0 ")));
    }
    assert!(p.omitted_turns > 0);
}

#[test]
fn oversize_newest_line_is_cut_and_keeps_tag() {
    let big = "x".repeat(70_000);
    let mut items = Vec::new();
    for sid in ["aaa", "bbb", "ccc"] {
        let s = session(sid, Some("t"), 3);
        let texts: Vec<&str> = if sid == "aaa" {
            vec!["older one", "older two", "x"]
        } else {
            vec!["a", "b", "c"]
        };
        let mut turns = chain(&s, &texts);
        if sid == "aaa" {
            // Newest turn (t3) becomes a huge user paste.
            turns[2].role = carryover_format::Role::User;
            turns[2].text = big.clone();
        }
        items.push((s, turns));
    }
    let p = render(&items, &[], PackOptions::default(), &Redactor::builtin());
    assert!(p.text.contains("[cc:aaa/t3] user: xxx"), "tag kept");
    assert!(p.text.contains(carryover_gate::CUT_MARK), "cut marker");
    // Only the two older aaa turns are omitted, not the cut one.
    assert_eq!(p.omitted_turns, 2);
}

#[test]
fn pack_never_exceeds_limit_with_facts() {
    let long = "y".repeat(5_000);
    let texts: Vec<&str> = (0..30).map(|_| long.as_str()).collect();
    let items: Vec<_> = ["aaa", "bbb", "ccc"]
        .iter()
        .map(|sid| {
            let s = session(sid, Some("title"), 30);
            let t = chain(&s, &texts);
            (s, t)
        })
        .collect();
    let facts: Vec<Fact> = (0..50)
        .map(|_| fact(&"z".repeat(200), "aaa", "t1"))
        .collect();
    let p = render(&items, &facts, PackOptions::default(), &Redactor::builtin());
    assert!(
        p.text.chars().count() <= MAX_PACK_CHARS,
        "{}",
        p.text.chars().count()
    );
}

#[test]
fn facts_alone_cannot_exceed_limit() {
    let s = session("aaa", Some("t"), 1);
    let items = vec![(s.clone(), chain(&s, &["hi"]))];
    let facts: Vec<Fact> = (0..400)
        .map(|_| fact(&"f".repeat(900), "aaa", "t1"))
        .collect();
    let p = render(&items, &facts, PackOptions::default(), &Redactor::builtin());
    assert!(
        p.text.chars().count() <= MAX_PACK_CHARS,
        "{}",
        p.text.chars().count()
    );
    assert!(p.text.contains("[cc:aaa/t1] user: hi"), "turns keep room");
}
