use mod_api_stable::{StableDraftDecision, StableItemBuildContext, StableItemBuildHook};

use crate::item_stats::win_rates;
use crate::{build_config, smart_builds};

const MOD_ITEM_SCORE_BONUS: f32 = 0.5;

// Bonus for a support item on a support that prefers them (Smart Builds rule
// 9): above the mod's other items, below the engine's own class picks. The
// score scale is undocumented, so this is a guess.
const SUPPORT_ITEM_SCORE_BONUS: f32 = 1.0;

// Bonus for a heal, shield or buff item on a support that prefers those (Smart
// Builds rule 17).
const ALLY_AID_ITEM_SCORE_BONUS: f32 = 1.5;

pub struct ConfiguredBuilds;

impl StableItemBuildHook for ConfiguredBuilds {
    fn id(&self) -> String {
        "riot_items_tfm2.configured_builds".to_string()
    }

    fn priority(&self) -> i32 {
        100
    }

    fn score_item(
        &self,
        ctx: &StableItemBuildContext<'_>,
        candidate: usize,
        base_score: f32,
    ) -> StableDraftDecision {
        let _probe = crate::perf::Probe::start(crate::perf::Section::ScoreItem);
        let Some(key) = ctx.item_key(candidate) else {
            return StableDraftDecision::Pass;
        };
        // Nudge by the item's balance patches, so how often it is built follows
        // its nerfs and buffs, and by how this champion has done with it.
        let lean = crate::patches::leaning(key) * crate::patches::LEAN_SCORE
            + win_rates::lean(lineup_table(ctx).as_deref(), ctx.champion_key(), key)
                * win_rates::LEAN_SCORE;
        // Items the engine already wants keep its ranking, plus the patch lean.
        if base_score > 0.0 {
            return if lean == 0.0 {
                StableDraftDecision::Pass
            } else {
                StableDraftDecision::Add(lean)
            };
        }
        // Boots reach a build only through Smart Builds' boots rule, never the
        // ranking.
        if !crate::strategy_ui::is_mod_final_item(key) || smart_builds::is_boots(key) {
            return StableDraftDecision::Pass;
        }
        // Only push items the champion could keep under the Smart Builds rules,
        // so mages are not pushed into Death's Dance.
        let fit = champion_fit(ctx);
        if smart_builds::Budget::empty(fit).rejects(key).is_some() {
            return StableDraftDecision::Pass;
        }
        if fit.is_preferred_aid_item(key) {
            return StableDraftDecision::Add(ALLY_AID_ITEM_SCORE_BONUS + lean);
        }
        if fit.is_preferred_support_item(key) {
            return StableDraftDecision::Add(SUPPORT_ITEM_SCORE_BONUS + lean);
        }
        StableDraftDecision::Add(MOD_ITEM_SCORE_BONUS + lean)
    }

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
        repair_build(ctx, &mut build, &merged.pinned);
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
        enforce_smart_build(ctx, &mut build, &merged.pinned, &merged.reserved, later_open);
        if own_team_only {
            own = remember_pinned_build(ctx, &build);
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

// Mends a build the game handed over with items no athlete can buy, before
// the Smart Builds pass. With the game's items taken out of every catalog
// (`tactics::vanilla_removal`), the game's AI can still pick one by key. The
// engine buys strictly in build order, so a slot it cannot buy stalls every
// slot after it: an athlete whose first item was one ends the match with
// nothing. Pinned slots are the player's and stay.
//
// - A removed data item becomes the mod's stand-in
//   (`driver::removed_item_stand_in`).
// - A classic item at the game's own catalog entry becomes the mod's copy
//   under the same key, should the host's catalog still hold both.
// - Every other slot that names nothing in the catalog, and every slot
//   missing from a build shorter than the game's four, takes a fresh pick
//   ([`fresh_pick`]).
fn repair_build(ctx: &StableItemBuildContext<'_>, build: &mut Vec<usize>, pinned: &[bool]) {
    let is_pinned = |slot: usize| pinned.get(slot).copied().unwrap_or(false);
    let replaced = crate::tactics::driver::game_items_replaced();
    let before = build.clone();
    // Slots to fill once every named one is settled, so a fresh pick never
    // takes a stand-in's item.
    let mut holes: Vec<usize> = Vec::new();
    for slot in 0..build.len() {
        if is_pinned(slot) {
            continue;
        }
        let index = build[slot];
        let Some(key) = ctx.item_key(index) else {
            holes.push(slot);
            continue;
        };
        if crate::tactics::driver::is_removed_game_item(key) {
            let stand_in = crate::tactics::driver::removed_item_stand_in(key)
                .and_then(|stand_in| mod_copy_index(ctx, stand_in))
                .filter(|stand_in| !build.contains(stand_in));
            match stand_in {
                Some(stand_in) => build[slot] = stand_in,
                None => holes.push(slot),
            }
            continue;
        }
        if replaced {
            if let Some(copy) = mod_copy_index(ctx, key).filter(|&copy| copy != index) {
                build[slot] = copy;
            }
        }
    }
    while build.len() < build_config::game_slots() {
        holes.push(build.len());
        // A placeholder no catalog entry has, until the hole is filled.
        build.push(usize::MAX);
    }
    for &slot in &holes {
        let pick = fresh_pick(ctx, &build[..]).unwrap_or(usize::MAX);
        build[slot] = pick;
    }
    // A hole nothing could fill goes, rather than leave a slot the engine
    // stalls on; pins keep their places only if nothing ahead of them goes.
    let mut slot = 0;
    build.retain(|&index| {
        let keep = index != usize::MAX || is_pinned(slot);
        slot += 1;
        keep
    });
    if *build != before {
        crate::match_builds::log("build.repair", || {
            let keys = |build: &[usize]| {
                build
                    .iter()
                    .map(|&index| ctx.item_key(index).unwrap_or("?"))
                    .collect::<Vec<_>>()
            };
            format!(
                "{}: {:?} -> {:?}",
                ctx.champion_key(),
                keys(&before),
                keys(&build[..])
            )
        });
    }
}

// The catalog index of the mod's item under `key`: the last entry of that key,
// since the builder lists the game's classic items before every mod item.
fn mod_copy_index(ctx: &StableItemBuildContext<'_>, key: &str) -> Option<usize> {
    ctx.item_keys().iter().rposition(|&other| other == key)
}

// A final for a slot of `build` that holds nothing buyable: one the champion's
// Smart Builds fit accepts beside the rest of the build, highest patch and
// win-rate lean first. Ties go to the first from an offset taken from the
// champion's key, so the champions this happens to do not all get one item.
// The Smart Builds pass after it still applies every rule.
fn fresh_pick(ctx: &StableItemBuildContext<'_>, build: &[usize]) -> Option<usize> {
    let count = ctx.item_count();
    if count == 0 {
        return None;
    }
    let fit = champion_fit(ctx);
    let mut budget = smart_builds::Budget::empty(fit);
    for &index in build {
        if let Some(key) = ctx.item_key(index) {
            budget.take(key);
        }
    }
    let table = lineup_table(ctx);
    let lean = |key: &str| {
        crate::patches::leaning(key) * crate::patches::LEAN_SCORE
            + win_rates::lean(table.as_deref(), ctx.champion_key(), key) * win_rates::LEAN_SCORE
    };
    let offset = ctx
        .champion_key()
        .bytes()
        .fold(0usize, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte as usize));
    let mut best: Option<(usize, f32)> = None;
    for step in 0..count {
        let index = (offset + step) % count;
        if build.contains(&index) || !is_selectable_final(ctx, index) {
            continue;
        }
        let Some(key) = ctx.item_key(index) else {
            continue;
        };
        if !crate::strategy_ui::is_mod_final_item(key)
            || smart_builds::is_boots(key)
            || crate::tactics::driver::is_removed_game_item(key)
            || !budget.suits_champion(key)
            || budget.rejects(key).is_some()
        {
            continue;
        }
        let score = lean(key);
        if !matches!(best, Some((_, top)) if top >= score) {
            best = Some((index, score));
        }
    }
    best.map(|(index, _)| index)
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
// `win_rates::for_lineup`).
fn lineup_table(ctx: &StableItemBuildContext<'_>) -> Option<std::sync::Arc<win_rates::Table>> {
    win_rates::for_lineup(&ctx.ally_champions(), &ctx.enemy_champions())
}

// Under `own_team_only`, records the pin-aware build (pins merged into the
// engine's build, then the Smart Builds pass) for
// `tactics::spawn_paste_pinned_build` to give only the player's athletes.
// Returns it for the tactics panel, or `None` when no pin applies.
fn remember_pinned_build(
    ctx: &StableItemBuildContext<'_>,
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
    repair_build(ctx, &mut pinned, &merged.pinned);
    enforce_smart_build(ctx, &mut pinned, &merged.pinned, &merged.reserved, later_open);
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
    let table = lineup_table(ctx);
    smart_builds::enforce(
        ctx.item_count(),
        build,
        pinned,
        reserved,
        later_open,
        champion_fit(ctx),
        boots.and_then(|boots| ctx.item_index(boots)),
        |index| {
            ctx.item_key(index)
                .map_or(0.0, |key| win_rates::lean(table.as_deref(), ctx.champion_key(), key))
        },
        |index| ctx.item_key(index).map(str::to_string),
        |index| ctx.item_category(index),
        |index| is_selectable_final(ctx, index),
    );
}
