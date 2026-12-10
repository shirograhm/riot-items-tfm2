//! TEMPORARY 0.8.0 diagnostic: whether the host still calls `score_item`
//! before `decide_build`, and on what scale its base scores are. Writes
//! `build-diag.log` beside the DLL. Delete this file and its three calls in
//! `item_build_hook` once answered.

use std::collections::HashMap;
use std::io::Write;
use std::sync::Mutex;

use mod_api_stable::StableItemBuildContext;

pub(crate) const ENABLED: bool = true;

// Lines written in one session at most; one per player build.
const MAX_LINES: usize = 400;
// Engine-scored candidates listed per line, highest first.
const TOP: usize = 6;

#[derive(Default)]
struct Tally {
    calls: usize,
    // Candidates the engine itself scored above zero.
    known: usize,
    min_base: f32,
    max_base: f32,
    // (item key, base score) of the engine's best candidates.
    top: Vec<(String, f32)>,
    // Highest score this mod handed an item the engine scored at zero.
    best_added: Option<(String, f32)>,
}

struct Log {
    file: Option<std::fs::File>,
    lines: usize,
    tallies: HashMap<String, Tally>,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

fn player(ctx: &StableItemBuildContext<'_>) -> String {
    format!(
        "{}/{:?}/{}",
        ctx.team(),
        ctx.lane().map(|lane| lane.code()),
        ctx.champion_key()
    )
}

fn with_log(f: impl FnOnce(&mut Log)) {
    let Ok(mut guard) = LOG.lock() else {
        return;
    };
    let log = guard.get_or_insert_with(|| Log {
        file: std::fs::File::create(crate::config::mod_dir().join("build-diag.log")).ok(),
        lines: 0,
        tallies: HashMap::new(),
    });
    f(log);
}

// One `score_item` call: the engine's score, and what this mod returned for
// it (`None` = Pass).
pub(crate) fn scored(
    ctx: &StableItemBuildContext<'_>,
    candidate: usize,
    base_score: f32,
    added: Option<f32>,
) {
    if !ENABLED {
        return;
    }
    let key = ctx.item_key(candidate).unwrap_or("?").to_string();
    let player = player(ctx);
    with_log(|log| {
        let tally = log.tallies.entry(player).or_default();
        if tally.calls == 0 {
            tally.min_base = base_score;
            tally.max_base = base_score;
        }
        tally.calls += 1;
        tally.min_base = tally.min_base.min(base_score);
        tally.max_base = tally.max_base.max(base_score);
        if base_score > 0.0 {
            tally.known += 1;
            if !tally.top.iter().any(|(other, _)| *other == key) {
                tally.top.push((key.clone(), base_score));
                tally
                    .top
                    .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                tally.top.truncate(TOP);
            }
        } else if let Some(added) = added {
            let score = base_score + added;
            if !matches!(tally.best_added, Some((_, best)) if best >= score) {
                tally.best_added = Some((key, score));
            }
        }
    });
}

// One `decide_build` call: the engine's build and what this mod returns.
pub(crate) fn decided(ctx: &StableItemBuildContext<'_>, result: &[usize]) {
    if !ENABLED {
        return;
    }
    let keys = |build: &[usize]| {
        build
            .iter()
            .map(|&index| ctx.item_key(index).unwrap_or("?"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let base = keys(ctx.base_build());
    let out = if result.is_empty() {
        "(engine's)".to_string()
    } else {
        keys(result)
    };
    let player = player(ctx);
    let items = ctx.item_count();
    with_log(|log| {
        if log.lines >= MAX_LINES {
            return;
        }
        let tally = log.tallies.remove(&player).unwrap_or_default();
        let top = tally
            .top
            .iter()
            .map(|(key, score)| format!("{key}={score:.3}"))
            .collect::<Vec<_>>()
            .join(" ");
        let added = tally
            .best_added
            .map(|(key, score)| format!("{key}={score:.3}"))
            .unwrap_or_else(|| "-".to_string());
        log.lines += 1;
        if let Some(file) = log.file.as_mut() {
            let _ = writeln!(
                file,
                "{player} items={items} score_item calls={} engine-scored={} base[{:.3}..{:.3}] \
                 top=[{top}] best-mod-add={added} | base=[{base}] -> out=[{out}]",
                tally.calls, tally.known, tally.min_base, tally.max_base,
            );
            let _ = file.flush();
        }
    });
}
