//! The export text: one fixed layout, every part redacted with `KindSet::All`.

use crate::{MAX_PACK_CHARS, sha256_hex};
use carryover_clean::{KindSet, Redactor};
use carryover_format::{Fact, Role, Session, Turn, main_thread};

/// Ends a turn line that was cut to fit the pack budget.
pub const CUT_MARK: &str = " [… cut]\n";

/// Room per session for the "omitted" lines and the subagent heading.
/// Most chars the facts section may use.
pub const MAX_FACTS_CHARS: usize = MAX_PACK_CHARS / 4;
const MARKER_RESERVE: usize = 128;

/// What the user previews and what is sent: the same bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PackOptions {
    pub include_sidechain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub text: String,
    /// `sha256:<hex>` of `text`.
    pub hash: String,
    pub redactions: usize,
    pub omitted_turns: usize,
}

struct Redacting<'a> {
    r: &'a Redactor,
    count: usize,
}

impl Redacting<'_> {
    fn text(&mut self, s: &str) -> String {
        let (out, hits) = self.r.redact(s, KindSet::All);
        self.count += hits.len();
        out
    }
}

fn role(r: &Role) -> &'static str {
    match r {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::ToolSummary => "tool",
    }
}

/// Keep the newest lines that fit in `budget` characters. When the newest
/// line alone is over the budget, keep its start (tag included) and end it
/// with `CUT_MARK`, so one huge paste does not hide the whole session.
fn fit(mut lines: Vec<String>, budget: usize) -> (Vec<String>, usize) {
    let mut used = 0;
    let mut keep = 0;
    for l in lines.iter().rev() {
        let n = l.chars().count();
        if used + n > budget {
            break;
        }
        used += n;
        keep += 1;
    }
    if keep == 0
        && let Some(last) = lines.last_mut()
    {
        let tag_end = last.find(": ").map_or(0, |i| i + 2);
        let room = budget.saturating_sub(CUT_MARK.chars().count());
        if room >= last[..tag_end].chars().count() && tag_end > 0 {
            let mut cut: String = last.trim_end_matches('\n').chars().take(room).collect();
            cut.push_str(CUT_MARK);
            *last = cut;
            keep = 1;
        }
    }
    let omitted = lines.len() - keep;
    (lines.into_iter().skip(omitted).collect(), omitted)
}

fn push_lines(out: &mut String, lines: Vec<String>, omitted: usize) {
    if omitted > 0 {
        out.push_str(&format!("[… {omitted} earlier turns omitted]\n"));
    }
    for l in lines {
        out.push_str(&l);
    }
}

pub fn render(
    items: &[(Session, Vec<Turn>)],
    facts: &[Fact],
    opts: PackOptions,
    r: &Redactor,
) -> Preview {
    let mut red = Redacting { r, count: 0 };
    let mut out = String::new();
    out.push_str("# Carryover context\n");
    out.push_str(&format!(
        "Approved sessions: {}. Use this as context only. Cite the [session/turn] tag of any part you use.\n",
        items.len()
    ));
    if !facts.is_empty() {
        out.push_str("\n## Facts\n");
        // Facts get at most a quarter of the limit, so turns keep room.
        let mut used = 0;
        let mut omitted = 0;
        for f in facts {
            let line = format!(
                "- {} [{}/{}]\n",
                red.text(&f.text),
                f.source.session.as_str(),
                f.source.turn
            );
            let n = line.chars().count();
            if omitted > 0 || used + n > MAX_FACTS_CHARS {
                omitted += 1;
                continue;
            }
            used += n;
            out.push_str(&line);
        }
        if omitted > 0 {
            out.push_str(&format!("[… {omitted} facts omitted]\n"));
        }
    }
    // Headings first, so the turn budget is what is left of the limit.
    let headings: Vec<String> = items
        .iter()
        .map(|(s, _)| {
            let title = s
                .title
                .as_deref()
                .map(|t| red.text(t))
                .unwrap_or_else(|| "untitled".to_string());
            let mut meta = vec![format!("Date: {}", s.started.strftime("%Y-%m-%d"))];
            if let Some(f) = &s.folder {
                meta.push(format!("Folder: {}", red.text(f)));
            }
            if !s.models.is_empty() {
                meta.push(format!("Models: {}", s.models.join(", ")));
            }
            format!(
                "\n## Session {}: {}\n{}\n\n",
                s.id.as_str(),
                title,
                meta.join(" · ")
            )
        })
        .collect();
    let fixed = out.chars().count()
        + headings.iter().map(|h| h.chars().count()).sum::<usize>()
        + items.len() * MARKER_RESERVE;
    let budget = MAX_PACK_CHARS.saturating_sub(fixed) / items.len().max(1);
    let mut omitted_total = 0;
    for ((s, turns), heading) in items.iter().zip(headings) {
        out.push_str(&heading);
        let mut line = |t: &Turn| {
            format!(
                "[{}/{}] {}: {}\n",
                s.id.as_str(),
                t.id,
                role(&t.role),
                red.text(&t.text)
            )
        };
        let main: Vec<String> = main_thread(turns, s.leaf.as_deref())
            .into_iter()
            .map(&mut line)
            .collect();
        let (kept, omitted) = fit(main, budget);
        let used: usize = kept.iter().map(|l| l.chars().count()).sum();
        omitted_total += omitted;
        push_lines(&mut out, kept, omitted);
        if opts.include_sidechain {
            let mut side: Vec<&Turn> = turns.iter().filter(|t| t.sidechain).collect();
            side.sort_by(|a, b| a.ts.cmp(&b.ts).then(a.id.cmp(&b.id)));
            if !side.is_empty() {
                out.push_str("\n### Subagent turns\n");
                let lines: Vec<String> = side.into_iter().map(&mut line).collect();
                let (kept, omitted) = fit(lines, budget.saturating_sub(used));
                omitted_total += omitted;
                push_lines(&mut out, kept, omitted);
            }
        }
    }
    Preview {
        hash: format!("sha256:{}", sha256_hex(out.as_bytes())),
        text: out,
        redactions: red.count,
        omitted_turns: omitted_total,
    }
}
