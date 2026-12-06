use std::collections::{HashMap, HashSet};

use crate::Turn;

/// Return the main thread, root first. Start at `leaf`, or at the latest
/// non-sidechain turn when `leaf` is `None` or unknown. Walk `parent` to the root.
pub fn main_thread<'a>(turns: &'a [Turn], leaf: Option<&str>) -> Vec<&'a Turn> {
    let index: HashMap<&str, &Turn> = turns.iter().map(|t| (t.id.as_str(), t)).collect();
    let start = leaf
        .and_then(|l| index.get(l).copied())
        .or_else(|| turns.iter().filter(|t| !t.sidechain).max_by_key(|t| t.ts));
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = start;
    while let Some(t) = cur {
        if !seen.insert(t.id.as_str()) {
            break;
        }
        out.push(t);
        cur = t.parent.as_deref().and_then(|p| index.get(p).copied());
    }
    out.reverse();
    out
}
