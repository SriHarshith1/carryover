#![forbid(unsafe_code)]
//! Turn raw adapter records into the open-format session and turns.

mod redact;
mod summary;

pub use redact::{Hit, KindSet, RedactKind, Redactor};

/// Version of the cleaning and redaction rules. Plan 1 output is version 1.
/// Bump it whenever cleaning or redaction changes, so the store cleans again.
pub const CLEAN_VERSION: u32 = 3;

use carryover_adapters::{RawKind, RawPart, RawRecord, RawSession};
use carryover_format::{Role, Session, SessionId, SessionStatus, Turn};
use jiff::Timestamp;
use std::collections::{HashMap, HashSet};

/// Where a draft turn gets its parent.
enum ParentSrc {
    /// Walk up from this record `uuid` (the record's own parent link).
    Walk(String),
    /// A turn made earlier from the same record or message.
    Fixed(String),
}

struct Draft {
    turn: Turn,
    parent: ParentSrc,
}

/// Clean a raw session. Secrets (`KindSet::Secrets`) are redacted here, so no
/// secret reaches the store. A session with no kept turn has `started` and
/// `ended` set to the Unix epoch.
pub fn clean(
    raw: &RawSession,
    app: &str,
    prefix: &str,
    source_hash: &str,
    redactor: &Redactor,
) -> (Session, Vec<Turn>) {
    let sid = SessionId::new(prefix, &raw.source_id);
    let key = |r: &RawRecord| r.message_id.clone().unwrap_or_else(|| r.uuid.clone());

    // Per assistant message: first record uuid and joined text.
    let mut first_of: HashMap<String, usize> = HashMap::new();
    let mut texts: HashMap<String, Vec<String>> = HashMap::new();
    for (i, r) in raw.records.iter().enumerate() {
        if r.kind != RawKind::Assistant {
            continue;
        }
        let k = key(r);
        first_of.entry(k.clone()).or_insert(i);
        let t = texts.entry(k).or_default();
        for p in &r.parts {
            if let RawPart::Text(s) = p
                && !s.trim().is_empty()
            {
                t.push(s.clone());
            }
        }
    }

    let mut used: HashSet<String> = HashSet::new();
    let mut drafts: Vec<Draft> = Vec::new();
    // record uuid -> id of the turn that stands for it when walking parents
    let mut rep: HashMap<String, String> = HashMap::new();
    let mut asst_of: HashMap<String, String> = HashMap::new(); // message key -> assistant turn id

    let mk = |id: String, parent: ParentSrc, role: Role, r: &RawRecord, text: String| Draft {
        turn: Turn {
            session: sid.clone(),
            id,
            parent: None,
            role,
            model: r.model.clone(),
            ts: r.ts,
            text,
            sidechain: r.sidechain,
        },
        parent,
    };
    let fresh = |used: &mut HashSet<String>, uuid: &str, n: usize, only: bool| {
        let id = if only && !used.contains(uuid) {
            uuid.to_string()
        } else {
            format!("{uuid}:tool{n}")
        };
        used.insert(id.clone());
        id
    };

    for (i, r) in raw.records.iter().enumerate() {
        let mut made: Vec<String> = Vec::new();
        let walk = || ParentSrc::Walk(r.uuid.clone());
        match r.kind {
            RawKind::Assistant => {
                let k = key(r);
                if first_of[&k] == i && !texts[&k].is_empty() {
                    used.insert(r.uuid.clone());
                    asst_of.insert(k.clone(), r.uuid.clone());
                    let text = texts[&k].join("\n\n");
                    drafts.push(mk(r.uuid.clone(), walk(), Role::Assistant, r, text));
                    made.push(r.uuid.clone());
                }
                let uses: Vec<_> = r
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        RawPart::ToolUse { name, input } => Some((name, input)),
                        _ => None,
                    })
                    .collect();
                let only = uses.len() == 1;
                let mut last_summary: Option<String> = None;
                for (n, (name, input)) in uses.into_iter().enumerate() {
                    let id = fresh(&mut used, &r.uuid, n, only);
                    // Only the first record of a message hangs under its text turn.
                    // Later records walk up, so they chain under earlier summaries.
                    let parent = match asst_of.get(&k) {
                        Some(a) if first_of[&k] == i => ParentSrc::Fixed(a.clone()),
                        _ => walk(),
                    };
                    let text = summary::tool_use(name, input, redactor);
                    drafts.push(mk(id.clone(), parent, Role::ToolSummary, r, text));
                    made.push(id.clone());
                    last_summary = Some(id);
                }
                // A record that made tool summaries stands for its last summary, so
                // the tool result and the next turn hang under it. Other records
                // of a text message stand for the assistant turn.
                if let Some(sum) = &last_summary {
                    rep.insert(r.uuid.clone(), sum.clone());
                } else if let Some(a) = asst_of.get(&k) {
                    rep.insert(r.uuid.clone(), a.clone());
                }
            }
            RawKind::User => {
                let text = r
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        RawPart::Text(s) if !s.trim().is_empty() => Some(s.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.is_empty() {
                    used.insert(r.uuid.clone());
                    drafts.push(mk(r.uuid.clone(), walk(), Role::User, r, text));
                    made.push(r.uuid.clone());
                }
                let errs: Vec<_> = r
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        RawPart::ToolResult {
                            is_error: true,
                            text,
                        } => Some(text),
                        _ => None,
                    })
                    .collect();
                let only = errs.len() == 1;
                for (n, text) in errs.into_iter().enumerate() {
                    let id = fresh(&mut used, &r.uuid, n, only);
                    let t = summary::tool_error(text, redactor);
                    drafts.push(mk(id.clone(), walk(), Role::ToolSummary, r, t));
                    made.push(id);
                }
                if let Some(last) = made.last() {
                    rep.insert(r.uuid.clone(), last.clone());
                }
            }
        }
    }

    // Resolve parents: walk up the raw parent links to the nearest kept record.
    let up = |from: &str| -> Option<String> {
        let mut cur = raw.parents.get(from).cloned().flatten();
        let mut seen = HashSet::new();
        while let Some(id) = cur {
            if let Some(t) = rep.get(&id) {
                return Some(t.clone());
            }
            if !seen.insert(id.clone()) {
                return None;
            }
            cur = raw.parents.get(&id).cloned().flatten();
        }
        None
    };
    let mut turns: Vec<Turn> = Vec::with_capacity(drafts.len());
    for d in drafts {
        let mut t = d.turn;
        t.parent = match d.parent {
            ParentSrc::Fixed(id) => Some(id),
            ParentSrc::Walk(uuid) => up(&uuid),
        };
        t.text = redactor.redact(&t.text, KindSet::Secrets).0;
        turns.push(t);
    }

    let leaf = raw.leaf.as_ref().and_then(|l| {
        if let Some(t) = rep.get(l) {
            Some(t.clone())
        } else {
            up(l)
        }
    });

    let mut models: Vec<String> = Vec::new();
    for r in raw.records.iter().filter(|r| r.kind == RawKind::Assistant) {
        if let Some(m) = &r.model
            && !models.contains(m)
        {
            models.push(m.clone());
        }
    }
    let epoch = Timestamp::UNIX_EPOCH;
    let (started, ended) = if turns.is_empty() {
        (epoch, epoch)
    } else {
        (
            raw.records.iter().map(|r| r.ts).min().unwrap_or(epoch),
            raw.records.iter().map(|r| r.ts).max().unwrap_or(epoch),
        )
    };
    let status = if u64::from(raw.bad_lines) * 100 > u64::from(raw.total_lines) * 5 {
        SessionStatus::Partial
    } else {
        SessionStatus::Ok
    };
    let red = |t: &str| redactor.redact(t, KindSet::Secrets).0;
    let session = Session {
        id: sid,
        app: app.to_string(),
        title: raw
            .title
            .as_deref()
            .map(red)
            .or_else(|| fallback_title(&turns)),
        started,
        ended,
        folder: raw.records.iter().find_map(|r| r.cwd.as_deref()).map(red),
        git_branch: raw
            .records
            .iter()
            .find_map(|r| r.git_branch.as_deref())
            .map(red),
        models,
        turns: turns.len() as u32,
        private: false,
        status,
        source_hash: source_hash.to_string(),
        leaf,
    };
    (session, turns)
}

/// Most chars of a title made from the first prompt.
const FALLBACK_TITLE_CHARS: usize = 80;

/// Claude Code writes no title line for some short sessions. Use the first
/// line of the first main-thread user turn (already redacted) instead.
fn fallback_title(turns: &[Turn]) -> Option<String> {
    let t = turns
        .iter()
        .find(|t| t.role == Role::User && !t.sidechain)?;
    let line = t.text.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.chars().count() <= FALLBACK_TITLE_CHARS {
        return Some(line.to_string());
    }
    let mut cut: String = line.chars().take(FALLBACK_TITLE_CHARS).collect();
    cut.push('…');
    Some(cut)
}
