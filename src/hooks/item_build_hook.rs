use std::collections::HashMap;

use mod_api_stable::{StableItemBuildContext, StableItemBuildHook};

use crate::item_stats::win_rates;
use crate::{build_config, smart_builds};

// What [`slot_score`] starts a final at: any mod final; a support item on a
// support that prefers them (Smart Builds rule 9); a heal, shield or buff item
// on a support that prefers those (rule 17).
const MOD_ITEM_SCORE_BONUS: f32 = 0.5;
const SUPPORT_ITEM_SCORE_BONUS: f32 = 1.0;
const ALLY_AID_ITEM_SCORE_BONUS: f32 = 1.5;

pub struct ConfiguredBuilds;

impl StableItemBuildHook for ConfiguredBuilds {
    fn id(&self) -> String {
        "riot_items_tfm2.configured_builds".to_string()
    }

    fn priority(&self) -> i32 {
        100
    }

    // Game 0.8.0 never calls `score_item`, so every slot's pick is made here
    // ([`repick_build`]).
    fn decide_build(&self, ctx: &StableItemBuildContext<'_>) -> Vec<usize> {
        let _probe = crate::perf::Probe::start(crate::perf::Section::StableBuildHook);
        let base = ctx.base_build();
        // `ctx.team()` is only a 0/1 side index, so this hook cannot tell the
        // player's side apart; `own_team_only` hands configured builds to the
        // native buy detour instead. Smart Builds still runs here, since it
        // shapes builds whoever owns them.
        let own_team_only = build_config::own_team_only_enabled();
        let configured = if own_team_only {
            None
        } else {
            self.configured_build(ctx)
        };
        let merged = configured.unwrap_or_else(|| build_config::MergedBuild {
            items: base.to_vec(),
            pinned: Vec::new(),
            reserved: Vec::new(),
        });
        let mut build = merged.items;
        let mut pinned = merged.pinned;
        let picker = Picker::new(ctx);
        repick_build(ctx, &picker, &mut build, &mut pinned);
        // The player's athlete's build when `own_team_only` makes it differ
        // from `build`.
        let mut own = None;

        // Under `own_team_only` this build reaches both teams, so it ignores
        // pins; the pin-aware build goes to the spawn injector instead (see
        // `remember_pinned_build`).
        let later_open = !own_team_only
            && build_config::later_slot_open(&build_config::pin_row(
                ctx.champion_key(),
                champion_role(ctx),
            ));
        enforce_smart_build(ctx, &picker, &mut build, &pinned, &merged.reserved, later_open);
        if own_team_only {
            own = remember_pinned_build(ctx, &picker, &build);
        }
        note_for_match_panel(ctx, &build, own.as_deref());

        if build.is_empty() || build == base {
            Vec::new()
        } else {
            build
        }
    }
}

impl ConfiguredBuilds {
    // Not team-gated: a build applies to whoever plays the champion, enemies
    // included, unless `own_team_only` is on.
    fn configured_build(
        &self,
        ctx: &StableItemBuildContext<'_>,
    ) -> Option<build_config::MergedBuild> {
        let config = build_config::load_cached();
        if config.is_empty() {
            return None;
        }

        // The host states the lane, so role builds need no guessing.
        let role = ctx
            .lane()
            .map(|lane| build_config::Role::from_lane_code(lane.code() as usize))
            .unwrap_or(build_config::Role::Any);

        build_config::build_for_champion(
            &config,
            ctx.champion_key(),
            role,
            |key| ctx.item_index(key),
            ctx.base_build(),
        )
    }
}

const SELECTABLE_FINAL_TIER: usize = 4;

fn is_selectable_final(ctx: &StableItemBuildContext<'_>, index: usize) -> bool {
    ctx.item_tier(index)
        .is_some_and(|tier| tier >= SELECTABLE_FINAL_TIER)
}

// Game 0.8.0 never calls `score_item` (measured 12-09: 400 builds, 0 calls),
// so the engine's builds are its own narrow picks, the six classic
// radiants over and over and often one twice. The mod picks instead: every
// slot that is not the player's pin is chosen by [`Picker::pick`], in order, and
// the engine's item only stands when nothing can be picked. The Smart Builds
// pass after this still applies every rule.
//
// `pinned` leaves as long as `build` and lined up with it.
fn repick_build(
    ctx: &StableItemBuildContext<'_>,
    picker: &Picker<'_>,
    build: &mut Vec<usize>,
    pinned: &mut Vec<bool>,
) {
    let engine = build.clone();
    while build.len() < build_config::game_slots() {
        build.push(usize::MAX);
    }
    pinned.resize(build.len(), false);
    // Cleared first, so no pick is ruled out by the engine item it replaces.
    for slot in 0..build.len() {
        if !pinned[slot] {
            build[slot] = usize::MAX;
        }
    }
    for slot in 0..build.len() {
        if pinned[slot] {
            continue;
        }
        build[slot] = picker.pick(ctx, &build[..])
            .or_else(|| {
                engine
                    .get(slot)
                    .and_then(|&index| buyable_engine_item(ctx, index))
                    .filter(|index| !build.contains(index))
            })
            .unwrap_or(usize::MAX);
    }
    // A slot nothing could fill goes, rather than leave one the engine stalls
    // on (it buys strictly in order); pins keep their places only if nothing
    // ahead of them goes, and their marks move up with them.
    let (kept, marks) = build
        .iter()
        .copied()
        .zip(pinned.iter().copied())
        .filter(|&(index, pin)| index != usize::MAX || pin)
        .unzip();
    *build = kept;
    *pinned = marks;
    crate::match_builds::log("build.repick", || {
        let keys = |build: &[usize]| {
            build
                .iter()
                .map(|&index| ctx.item_key(index).unwrap_or("?"))
                .collect::<Vec<_>>()
        };
        format!(
            "{}: {:?} -> {:?}",
            ctx.champion_key(),
            keys(&engine),
            keys(&build[..])
        )
    });
}

// The engine's item at catalog `index` in a form an athlete can buy, for a
// slot [`Picker::pick`] could not fill: a removed data item becomes the mod's
// stand-in (`driver::removed_item_stand_in`), and a classic item at the game's
// own catalog entry the mod's copy under the same key.
fn buyable_engine_item(ctx: &StableItemBuildContext<'_>, index: usize) -> Option<usize> {
    let key = ctx.item_key(index)?;
    if crate::tactics::driver::is_removed_game_item(key) {
        return crate::tactics::driver::removed_item_stand_in(key)
            .and_then(|stand_in| mod_copy_index(ctx, stand_in));
    }
    if crate::tactics::driver::game_items_replaced() {
        return mod_copy_index(ctx, key);
    }
    Some(index)
}

// The catalog index of the mod's item under `key`: the last entry of that key,
// since the builder lists the game's classic items before every mod item.
fn mod_copy_index(ctx: &StableItemBuildContext<'_>, key: &str) -> Option<usize> {
    ctx.item_keys().iter().rposition(|&other| other == key)
}

// Width of the per-lineup spread added to every candidate's score: wider than
// the patch and win-rate leans together (0.2 each at full lean), so a lineup
// decides between items the rules rate alike, narrower than the gap the aid
// and support preferences open.
const PICK_SPREAD: f32 = 0.45;

// What the picks of one player's build are made from: the same for every slot,
// so it is worked out once per build rather than once per slot.
struct Picker<'a> {
    fit: smart_builds::Fit,
    table: Option<std::sync::Arc<win_rates::Table>>,
    // Every final the champion could be given, as (catalog index, key, score),
    // with the spread fixed by the match's lineup ([`lineup_seed`]). Never
    // boots (rule 7 places those), never an item no athlete can buy.
    finals: Vec<(usize, &'a str, f32)>,
}

impl<'a> Picker<'a> {
    fn new(ctx: &StableItemBuildContext<'a>) -> Self {
        let fit = champion_fit(ctx);
        let table = lineup_table(ctx);
        let seed = lineup_seed(ctx);
        let keys = ctx.item_keys();
        let replaced = crate::tactics::driver::game_items_replaced();
        // A classic key listed twice is bought through the mod's entry, the
        // last of the two, only.
        let last: HashMap<&str, usize> = keys
            .iter()
            .enumerate()
            .map(|(index, &key)| (key, index))
            .collect();
        let budget = smart_builds::Budget::empty(fit);
        let finals = keys
            .iter()
            .enumerate()
            .filter(|&(index, key)| {
                is_selectable_final(ctx, index)
                    && (!replaced || last.get(key) == Some(&index))
                    && crate::strategy_ui::is_mod_final_item(key)
                    && !smart_builds::is_boots(key)
                    && !crate::tactics::driver::is_removed_game_item(key)
                    && budget.suits_champion(key)
            })
            .map(|(index, &key)| {
                let score = slot_score(fit, ctx.champion_key(), key, table.as_deref(), seed);
                (index, key, score)
            })
            .filter(|&(_, _, score)| score.is_finite())
            .collect();
        Self { fit, table, finals }
    }

    // The best final for the next open slot of `build` by [`slot_score`], the
    // first of equals: one the champion's Smart Builds fit accepts beside what
    // `build` already holds.
    fn pick(&self, ctx: &StableItemBuildContext<'_>, build: &[usize]) -> Option<usize> {
        let mut budget = smart_builds::Budget::empty(self.fit);
        for &index in build {
            if let Some(key) = ctx.item_key(index) {
                budget.take(key);
            }
        }
        let mut best: Option<(usize, f32)> = None;
        for &(index, key, score) in &self.finals {
            // The score first, being the cheapest to rule an item out by.
            if matches!(best, Some((_, top)) if top >= score)
                || build.contains(&index)
                || budget.rejects(key).is_some()
            {
                continue;
            }
            best = Some((index, score));
        }
        best.map(|(index, _)| index)
    }
}

// How much a final is wanted in one build slot, the same for all six: the aid
// and support preferences, then the patch and win-rate leans, plus the spread
// `seed` fixes. The first four slots are scored here by [`Picker::pick`], the
// 5th and 6th by the buy detour (`tactics::ranked_extra_pick`).
pub(crate) fn slot_score(
    fit: smart_builds::Fit,
    champion: &str,
    key: &str,
    table: Option<&win_rates::Table>,
    seed: u64,
) -> f32 {
    let preference = if fit.is_preferred_aid_item(key) {
        ALLY_AID_ITEM_SCORE_BONUS
    } else if fit.is_preferred_support_item(key) {
        SUPPORT_ITEM_SCORE_BONUS
    } else {
        MOD_ITEM_SCORE_BONUS
    };
    let lean = crate::patches::leaning(key) * crate::patches::LEAN_SCORE
        + win_rates::lean(table, champion, key) * win_rates::LEAN_SCORE;
    preference + lean + pick_spread(seed, key)
}

// FNV-1a, spelled out rather than std's hasher so every build of the mod, and
// every player in a multiplayer room, spreads a lineup the same way.
pub(crate) fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

pub(crate) const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

// What fixes one player's spread: their side, lane and champion, and both
// lineups. The same match decided twice (server pre-sim, then the live replay)
// gets the same builds; another lineup reshuffles them.
fn lineup_seed(ctx: &StableItemBuildContext<'_>) -> u64 {
    let mut hash = fnv(FNV_START, &(ctx.team() as u64).to_le_bytes());
    let lane = ctx.lane().map_or(u64::MAX, |lane| lane.code() as u64);
    hash = fnv(hash, &lane.to_le_bytes());
    hash = fnv(hash, ctx.champion_key().as_bytes());
    for champion in ctx.ally_champions() {
        hash = fnv(fnv(hash, b"a"), champion.as_bytes());
    }
    for champion in ctx.enemy_champions() {
        hash = fnv(fnv(hash, b"e"), champion.as_bytes());
    }
    hash
}

// A score in `[0, PICK_SPREAD)` for `key` under `seed`.
fn pick_spread(seed: u64, key: &str) -> f32 {
    let hash = fnv(seed, key.as_bytes());
    // The top 24 bits, which FNV mixes best, as a fraction.
    ((hash >> 40) as f32 / (1u64 << 24) as f32) * PICK_SPREAD
}

fn champion_role(ctx: &StableItemBuildContext<'_>) -> build_config::Role {
    ctx.lane()
        .map(|lane| build_config::Role::from_lane_code(lane.code() as usize))
        .unwrap_or(build_config::Role::Any)
}

fn champion_fit(ctx: &StableItemBuildContext<'_>) -> smart_builds::Fit {
    smart_builds::fit(ctx.champion_key(), champion_role(ctx))
}

// The win-rate table this match's builds are decided with (see
// `win_rates::for_lineup`), which has to know the champion itself.
fn lineup_table(ctx: &StableItemBuildContext<'_>) -> Option<std::sync::Arc<win_rates::Table>> {
    let mut allies = ctx.ally_champions();
    if !allies.contains(&ctx.champion_key()) {
        allies.push(ctx.champion_key());
    }
    win_rates::for_lineup(&allies, &ctx.enemy_champions())
}

// Under `own_team_only`, records the pin-aware build (pins merged into the
// engine's build, then the Smart Builds pass) for
// `tactics::spawn_paste_pinned_build` to give only the player's athletes.
// Returns it for the tactics panel, or `None` when no pin applies.
fn remember_pinned_build(
    ctx: &StableItemBuildContext<'_>,
    picker: &Picker<'_>,
    unpinned: &[usize],
) -> Option<Vec<usize>> {
    // Publishes the pin snapshot `pin_row` reads.
    build_config::load_cached();
    let mut row = build_config::pin_row(ctx.champion_key(), champion_role(ctx));
    row.resize(build_config::picker_slots(), None);
    let merged = build_config::merge_pin_row(&row, |key| ctx.item_index(key), ctx.base_build());
    if !merged.pinned.contains(&true) && merged.reserved.is_empty() {
        return None;
    }
    let later_open = build_config::later_slot_open(&row);
    let mut pinned = merged.items;
    let mut marks = merged.pinned;
    repick_build(ctx, picker, &mut pinned, &mut marks);
    enforce_smart_build(ctx, picker, &mut pinned, &marks, &merged.reserved, later_open);
    let keys = |build: &[usize]| {
        build
            .iter()
            .map(|&index| ctx.item_key(index).map(str::to_string))
            .collect::<Option<Vec<String>>>()
    };
    if let (Some(from), Some(to)) = (keys(unpinned), keys(&pinned)) {
        crate::own_team_log::line(|| {
            format!(
                "stable hook: {} lane={:?} side={:?} row={:?} shared={:?} pinned={:?}",
                ctx.champion_key(),
                champion_role(ctx),
                ctx.team(),
                row,
                from,
                to
            )
        });
        build_config::remember_pinned_build(ctx.champion_key(), row, from, to);
    }
    Some(pinned)
}

// Notes every build for the in-match tactics panel, which finds its match by
// lineup; `own` is the player's athlete's build when `own_team_only` makes it
// differ.
fn note_for_match_panel(ctx: &StableItemBuildContext<'_>, build: &[usize], own: Option<&[usize]>) {
    let keys = |build: &[usize]| {
        build
            .iter()
            .map(|&index| ctx.item_key(index).map(str::to_string))
            .collect::<Option<Vec<String>>>()
    };
    let Some(shared) = keys(build) else {
        return;
    };
    crate::match_builds::note_decision(
        ctx.champion_key(),
        ctx.lane().map(|lane| lane.code() as usize),
        &ctx.ally_champions(),
        &ctx.enemy_champions(),
        shared,
        own.and_then(keys),
    );
}

// The Smart Builds pass over a build from the host; the rules live in
// `smart_builds`, which the training-screen detour in `hook` also drives. No
// boots (rule 7) while the toggle is on "without boots".
fn enforce_smart_build(
    ctx: &StableItemBuildContext<'_>,
    picker: &Picker<'_>,
    build: &mut [usize],
    pinned: &[bool],
    reserved: &[usize],
    later_open: bool,
) {
    // Only this path sees the enemy lineup, which picks a tank's boots.
    let boots = build_config::smart_boots_enabled().then(|| {
        let enemies = ctx.enemy_champions();
        let boots = smart_builds::boots_for(ctx.champion_key(), champion_role(ctx), &enemies);
        build_config::remember_rule_boots(ctx.champion_key(), boots);
        boots
    });
    smart_builds::enforce(
        ctx.item_count(),
        build,
        pinned,
        reserved,
        later_open,
        picker.fit,
        boots.and_then(|boots| ctx.item_index(boots)),
        |index| {
            ctx.item_key(index)
                .map_or(0.0, |key| win_rates::lean(picker.table.as_deref(), ctx.champion_key(), key))
        },
        |index| ctx.item_key(index).map(str::to_string),
        |index| ctx.item_category(index),
        |index| is_selectable_final(ctx, index),
    );
}
