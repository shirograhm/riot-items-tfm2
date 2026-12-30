use mod_api_stable::*;
use std::cell::Cell;

mod build_config;
mod champion_traits;
mod hooks;
mod item_catalog;
mod item_stats;
mod item_tiers;
mod items;
mod multiplayer;
mod patches;
mod route_choice;
mod smart_builds;
mod tactics;
mod ui;
mod utils;
mod vfx;

use items::*;

pub(crate) use utils::buff_marks::BuffMarks;
pub(crate) use utils::constants::*;
pub(crate) use utils::elapsed::Elapsed;
pub(crate) use utils::heal_watch::{HealWatch, SelfCastWatch};
pub(crate) use utils::immobilize_watch::ImmobilizeWatch;
pub(crate) use utils::item_meta::ItemMeta;
pub(crate) use utils::jungle_kills::{champion_of, JungleKills};
pub(crate) use utils::proc_queue::ProcQueue;
pub(crate) use utils::shared_riches::SharedRiches;
pub(crate) use utils::unit_kills::UnitKills;
// Re-exported under their old names, so paths like `crate::config::ItemConfig`
// and `crate::strategy_ui::ICON_SHEET` keep working from every module.
pub(crate) use hooks::{hook, item_build_hook};
pub(crate) use ui::{
    item_cooldowns, item_counts, item_spend, match_builds, options_row, solo_rank_ui, strategy_ui,
};
pub(crate) use utils::{
    config, extra_stats, game_text, heal_shield_power, own_team_log, perf, upgrade_carry, voidspawns,
};
pub(crate) use vfx::{
    add_stack, immolate_burn, immolate_targets, immolate_wins, mark_immolate, note_immolate, refresh_buff, size_percent, sized_range, Annul,
    Energized, Eternity, Lifeline, Spellblade, SpellbladeBonus, Transmutation,
    TransmutationNumbers,
};

fn percent_of(value: usize, percent: f64) -> usize {
    (value as f64 * percent / 100.0).round() as usize
}

fn percent_of_i32(value: i32, percent: f64) -> i32 {
    (value as f64 * percent / 100.0).round() as i32
}

fn ticks(seconds: f64) -> usize {
    (seconds * TICKS_PER_SECOND).round() as usize
}

// A jungle camp or epic monster. Summoned units (Voidspawns, ghouls, bears and
// the like) and the nexus are none of the three either, so they are told apart
// by kind; a host too old to say calls them monsters.
fn is_monster(entity: &StableEntity<'_, '_>) -> bool {
    !entity.is_champion()
        && !entity.is_tower()
        && !entity.is_minion()
        && !matches!(
            entity.kind(),
            Some(EntityKindV1::Summon | EntityKindV1::Nexus)
        )
}

const LETHALITY_BY_KEY: &[(&str, usize)] = &[
    ("axiom_arc", 18),
    ("bastionbreaker", 22),
    ("collector", 10),
    ("edge_of_night", 15),
    ("hubris", 18),
    ("opportunity", 18),
    ("profane_hydra", 18),
    ("radiant_axiom_arc", 18),
    ("radiant_bastionbreaker", 22),
    ("radiant_collector", 10),
    ("radiant_edge_of_night", 15),
    ("radiant_hubris", 18),
    ("radiant_opportunity", 18),
    ("radiant_profane_hydra", 18),
    ("radiant_serpents_fang", 15),
    ("radiant_voltaic_cyclosword", 12),
    ("radiant_youmuus_ghostblade", 18),
    ("serpents_fang", 15),
    ("serrated_dirk", 10),
    ("voltaic_cyclosword", 12),
    ("youmuus_ghostblade", 18),
];

static LETHALITY_TABLE: std::sync::OnceLock<std::collections::HashMap<String, usize>> =
    std::sync::OnceLock::new();

fn record_lethality_table(configs: &std::collections::HashMap<String, config::ItemConfig>) {
    let table = LETHALITY_BY_KEY
        .iter()
        .map(|&(key, default)| {
            let value = configs
                .get(key)
                .and_then(|cfg| cfg.effect_lethality)
                .unwrap_or(default);
            (key.to_string(), value)
        })
        .collect();
    let _ = LETHALITY_TABLE.set(table);
}

// Lethality an item balance patch has given an item in place of the
// table's (`patches::live`). Empty while no patch has.
static LETHALITY_PATCHES: std::sync::RwLock<Option<std::collections::HashMap<String, usize>>> =
    std::sync::RwLock::new(None);
static LETHALITY_PATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Hands over the lethality of every item a patch has changed it for, in
// place of whatever was handed over before.
pub(crate) fn set_lethality_patches(patches: std::collections::HashMap<String, usize>) {
    let any = !patches.is_empty();
    if let Ok(mut held) = LETHALITY_PATCHES.write() {
        *held = any.then_some(patches);
    }
    LETHALITY_PATCHED.store(any, std::sync::atomic::Ordering::Relaxed);
}

fn total_lethality(ctx: &mut StableSim<'_>, player: usize) -> usize {
    let Some(table) = LETHALITY_TABLE.get() else {
        return 0;
    };
    let Some(keys) = ctx.get_player(player).map(|p| p.item_keys()) else {
        return 0;
    };
    if LETHALITY_PATCHED.load(std::sync::atomic::Ordering::Relaxed) {
        if let Ok(patches) = LETHALITY_PATCHES.read() {
            if let Some(patches) = patches.as_ref() {
                return keys
                    .iter()
                    .filter_map(|key| patches.get(key).or_else(|| table.get(key)))
                    .sum();
            }
        }
    }
    keys.iter().filter_map(|key| table.get(key)).sum()
}

fn has_buff(entity: &StableEntity<'_, '_>, name: &str) -> bool {
    (0..entity.buff_count()).any(|i| entity.buff_at(i).is_some_and(|b| b.name() == name))
}

fn lethality_multiplier(armor: i32, lethality: i32) -> f64 {
    if armor <= 0 || lethality <= 0 {
        return 1.0;
    }
    let effective_armor = (armor - lethality).max(0);
    (100 + armor) as f64 / (100 + effective_armor) as f64
}

#[derive(Clone, Copy)]
struct Penetration {
    game: usize,
    tick: usize,
    caster: usize,
    target: usize,
    damage: usize,
    armor: i32,
}

thread_local! {
    static PENETRATION: Cell<Option<Penetration>> = Cell::new(None);
}

fn apply_lethality(
    ctx: &mut StableSim<'_>,
    caster: usize,
    target: usize,
    lethality: usize,
    damage: &mut usize,
) {
    let armor = ctx
        .get_entity(target)
        .map(|t| t.stat().defence as i32)
        .unwrap_or(0);
    let game = heal_shield_power::game_of(ctx);
    let tick = ctx.tick();

    let already = PENETRATION.with(|cell| match cell.get() {
        Some(prev)
            if prev.game == game
                && prev.tick == tick
                && prev.caster == caster
                && prev.target == target
                && prev.damage == *damage =>
        {
            prev.armor
        }
        _ => 0,
    });

    let mult = lethality_multiplier((armor - already).max(0), lethality as i32);
    *damage = (*damage as f64 * mult).round() as usize;

    PENETRATION.with(|cell| {
        cell.set(Some(Penetration {
            game,
            tick,
            caster,
            target,
            damage: *damage,
            armor: already + lethality as i32,
        }))
    });
}

fn is_enemy_champion(ctx: &mut StableSim<'_>, caster: usize, target: usize) -> bool {
    let Some(caster_team) = ctx.get_entity(caster).map(|c| c.team()) else {
        return false;
    };
    ctx.get_entity(target)
        .map(|target_ref| target_ref.is_champion() && target_ref.team() != caster_team)
        .unwrap_or(false)
}

// Permanent adaptive force from an item, once a life: called on every `update`,
// so `marks` stands in for the buff until it shows. Where the lesser tier gives
// some too (`upgrades_from`, its buff), that goes: this tier's is the whole of
// it, whatever the lesser one's was set to.
fn apply_tiered_adaptive_force(
    ctx: &mut StableSim<'_>,
    player: usize,
    adaptive_force: i32,
    name: &str,
    upgrades_from: Option<&str>,
    marks: &mut BuffMarks,
) {
    let Some((champion_id, favors_ap)) = ctx.get_player(player).and_then(|p| {
        let champion_ref = p.champion()?;
        let stat = champion_ref.stat();
        Some((
            champion_ref.id(),
            stat.magic_power > stat.attack,
        ))
    }) else {
        return;
    };

    if marks.holds(ctx, champion_id, name) {
        return;
    }
    if let Some(lesser) = upgrades_from {
        ctx.entity_remove_buff(champion_id, lesser);
    }

    let buff = if favors_ap {
        BuffV1 {
            magic_power: adaptive_force,
            ..BuffV1::named(name)
        }
    } else {
        BuffV1 {
            attack: (adaptive_force as f64 * ADAPTIVE_FORCE_AD_RATIO).round() as i32,
            ..BuffV1::named(name)
        }
    };
    marks.add(ctx, champion_id, &buff);
}

// Enemy units (not turrets) within `range` of a spot, each as `with` makes
// it: its id, or its id and what the caller needs of it.
fn enemies_near<T>(
    ctx: &StableSim<'_>,
    team: usize,
    (x, y): (u64, u64),
    range: usize,
    with: impl Fn(&StableEntity<'_, '_>) -> T,
) -> Vec<T> {
    let range = (range * DISTANCE_UNITS_PER_RANGE) as i128;
    let range_sq = range * range;
    (0..ctx.entity_count())
        .filter_map(|index| ctx.entity_at(index))
        .filter(|e| e.is_alive() && !e.is_tower() && e.team() != team)
        .filter(|e| {
            let (ex, ey) = e.pos();
            let dx = ex as i128 - x as i128;
            let dy = ey as i128 - y as i128;
            dx * dx + dy * dy <= range_sq
        })
        .map(|e| with(&e))
        .collect()
}

// The enemies a Cleave splashes (Tiamat, Ravenous Hydra): every one other
// than `target` within `range` of it, by the game's own distance.
fn cleave_targets(ctx: &StableSim<'_>, caster_team: usize, target: usize, range: usize) -> Vec<usize> {
    let range = (range * DISTANCE_UNITS_PER_RANGE) as u64;
    let range_sq = range * range;

    let mut splashed = Vec::new();
    for index in 0..ctx.entity_count() {
        let Some(entity_ref) = ctx.entity_at(index) else {
            continue;
        };
        let id = entity_ref.id();
        if id == target {
            continue;
        }
        // Towers are enemy entities too, and Cleave is not meant for them.
        if !entity_ref.is_alive() || entity_ref.is_tower() || entity_ref.team() == caster_team {
            continue;
        }
        if ctx.distance_sq(target, id) > range_sq {
            continue;
        }
        splashed.push(id);
    }
    splashed
}

struct NativeTapExtension;

impl StableServerExtension for NativeTapExtension {
    fn before_management_tick(&self, ctx: &mut StableServerCtx<'_>) {
        tactics::driver::before_management_tick();
        // The article of an item balance patch that has just landed, where
        // the client's command for it did not get here first.
        patches::server_tick(ctx);
        // One atomic load once the server's item settings have been seen to.
        item_stats::sync_server_items(ctx);
        // And one once its game settings have the mod's match rules.
        utils::match_rules::sync_server(ctx);
        // The patch of the sets the Item Stats tab cannot place by seed: every
        // league's but the player's own.
        item_stats::place_captures(ctx);
    }

    fn after_management_tick(&self, _ctx: &mut StableServerCtx<'_>) {
        // Nothing here: the captures stay in memory and the totals live in the
        // save, which only a `StableClient` reaches (`item_stats::sync`).
    }

    fn handle_command(
        &self,
        ctx: &mut StableServerCtx<'_>,
        command: &StableCommand<'_>,
    ) -> CommandResultV1 {
        // The client's word that an item balance patch has landed: its
        // state and its article, now and not at the next management tick.
        // Or a player's builds, for every player in a multiplayer session.
        if patches::handle_command(ctx, command) || multiplayer::handle_command(ctx, command) {
            CommandResultV1::Handled
        } else {
            CommandResultV1::Pass
        }
    }

    fn on_server_start(&self, ctx: &mut StableServerCtx<'_>) {
        tactics::driver::on_server_start();
        // The players whose builds the last save's server held are not this
        // one's.
        multiplayer::server_started();
        // The mod's numbers for the game's own thirty items, into this
        // server's item settings, before it creates a match.
        item_stats::server_started();
        item_stats::sync_server_items(ctx);
        // The mod's match rules, starting gold first of them, into this
        // server's game settings, before it creates a match.
        utils::match_rules::server_started();
        utils::match_rules::sync_server(ctx);
        // What the server's side of the save has of the item patches, for
        // the test log.
        patches::server_started(ctx);
        // And its own Item Rules setting, not the last save's.
        item_tiers::server_started();

        match hook::install_hook() {
            // Tried once a run of the game, at its first server.
            None => {}
            Some(Ok(address)) => {
                eprintln!("riot_items_tfm2: hook_installed address=0x{address:x}");
            }
            Some(Err(error)) => {
                eprintln!("riot_items_tfm2: hook_refused error={error}");
                // Resolution failed diagnostics
                match hook::candidate_report() {
                    Ok(candidates) => {
                        eprintln!(
                            "riot_items_tfm2: hook_candidates count={}",
                            candidates.len()
                        );
                        for candidate in candidates {
                            eprintln!("riot_items_tfm2: hook_candidate {candidate}");
                        }
                    }
                    Err(error) => {
                        eprintln!("riot_items_tfm2: hook_candidates_failed error={error}");
                    }
                }
            }
        }
    }
}

fn init(host: &StableHost) -> StableMod {
    let mut reg = StableMod::new("riot_items_tfm2");
    // Before any build path can ask: modded champions' AD/AP tags, from their
    // own files. See `champion_traits::MOD_CHAMPIONS`.
    champion_traits::load_mod_champions();
    // And the game's own thirty items, from the mod's settings file: the
    // Smart Builds rules know what each gives from here on.
    item_stats::prime_game_items();
    let (configs, skipped) = config::load();
    // What of the player's config.json no item can use, which is otherwise
    // only seen as numbers that never change.
    if !skipped.is_empty() {
        const NAMED: usize = 20;
        let more = skipped.len().saturating_sub(NAMED);
        host.log(
            LogLevel::Warn,
            &format!(
                "riot_items_tfm2: config.json: {} value(s) not used, defaults kept: {}{}",
                skipped.len(),
                skipped[..skipped.len().min(NAMED)].join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            ),
        );
    }
    record_lethality_table(&configs);

    tactics::driver::on_mod_init();

    // What each World Atlas item pays its holder (Shared Riches), noted as the
    // items register below and handed to the match hook, which does the paying.
    let mut riches = SharedRiches::default();

    // Both macros note each key for the item catalog; the order below is for
    // people, by tier, then alphabetical. The `passive_crit` arm counts the
    // passive's crit at full stacks for Smart Builds, `boots` lists tier-3
    // boots in the editor beside the radiants, and `shared_riches` pays World
    // Atlas gold from the match hook.
    //
    // Every item is wrapped in `extra_stats::WithStats`, which adds the base
    // stats its `config.json` entry gives that the item does not read itself,
    // then in `perf::Timed`, which times its hooks and is where an item balance
    // patch reaches it; the constructor handed over with it is for that.
    macro_rules! configured {
        ($key:literal => $T:ty, shared_riches) => {{
            let item = configured!($key => $T);
            riches.add($key, item.shared_riches());
            item
        }};
        ($key:literal => $T:ty, boots) => {{
            let item = configured!($key => $T);
            strategy_ui::note_final_item($key);
            item
        }};
        ($key:literal => $T:ty, passive_crit) => {{
            let item = configured!($key => $T);
            smart_builds::note_passive_crit($key, item.max_passive_crit());
            item
        }};
        ($key:literal => $T:ty, spellblade) => {{
            let item = configured!($key => $T);
            Spellblade::note_bonus($key, item.spellblade_bonus());
            patches::note_refresh($key, |config| {
                Spellblade::note_bonus($key, <$T>::with_config(config).spellblade_bonus())
            });
            item
        }};
        ($key:literal => $T:ty, $also:ident, spellblade) => {{
            let item = configured!($key => $T, $also);
            Spellblade::note_bonus($key, item.spellblade_bonus());
            patches::note_refresh($key, |config| {
                Spellblade::note_bonus($key, <$T>::with_config(config).spellblade_bonus())
            });
            item
        }};
        ($key:literal => $T:ty, immolate) => {{
            let item = configured!($key => $T);
            let (flat, hp_percent) = item.immolate_numbers();
            note_immolate($key, flat, hp_percent);
            patches::note_refresh($key, |config| {
                let (flat, hp_percent) = <$T>::with_config(config).immolate_numbers();
                note_immolate($key, flat, hp_percent)
            });
            item
        }};
        ($key:literal => $T:ty) => {{
            extra_stats::learn($key, <$T>::with_config);
            let build: fn(&config::ItemConfig) -> extra_stats::WithStats<$T> = |config| {
                extra_stats::WithStats::new($key, <$T>::with_config(config), Some(config))
            };
            let config = configs.get($key);
            let item = extra_stats::WithStats::new(
                $key,
                config.map(<$T>::with_config).unwrap_or_default(),
                config,
            );
            item_stats::note_registered($key, StableItem::tier(&item));
            smart_builds::note_mod_item($key, &item);
            route_choice::note_mod_item($key, &item);
            match_builds::note_mod_item($key, &item);
            patches::note_mod_item($key, &item, build);
            perf::timed($key, item, build)
        }};
    }
    macro_rules! configured_radiant {
        ($key:literal => $T:ty, shared_riches) => {{
            let item = configured_radiant!($key => $T);
            riches.add($key, item.shared_riches());
            item
        }};
        ($key:literal => $T:ty, passive_crit) => {{
            let item = configured_radiant!($key => $T);
            smart_builds::note_passive_crit($key, item.max_passive_crit());
            item
        }};
        ($key:literal => $T:ty, spellblade) => {{
            let item = configured_radiant!($key => $T);
            Spellblade::note_bonus($key, item.spellblade_bonus());
            patches::note_refresh($key, |config| {
                Spellblade::note_bonus($key, <$T>::radiant_with_config(config).spellblade_bonus())
            });
            item
        }};
        ($key:literal => $T:ty, $also:ident, spellblade) => {{
            let item = configured_radiant!($key => $T, $also);
            Spellblade::note_bonus($key, item.spellblade_bonus());
            patches::note_refresh($key, |config| {
                Spellblade::note_bonus($key, <$T>::radiant_with_config(config).spellblade_bonus())
            });
            item
        }};
        ($key:literal => $T:ty, immolate) => {{
            let item = configured_radiant!($key => $T);
            let (flat, hp_percent) = item.immolate_numbers();
            note_immolate($key, flat, hp_percent);
            patches::note_refresh($key, |config| {
                let (flat, hp_percent) = <$T>::radiant_with_config(config).immolate_numbers();
                note_immolate($key, flat, hp_percent)
            });
            item
        }};
        ($key:literal => $T:ty) => {{
            extra_stats::learn($key, <$T>::radiant_with_config);
            let build: fn(&config::ItemConfig) -> extra_stats::WithStats<$T> = |config| {
                extra_stats::WithStats::new($key, <$T>::radiant_with_config(config), Some(config))
            };
            let config = configs.get($key);
            let item = extra_stats::WithStats::new(
                $key,
                config
                    .map(<$T>::radiant_with_config)
                    .unwrap_or_else(<$T>::radiant),
                config,
            );
            item_stats::note_registered($key, StableItem::tier(&item));
            smart_builds::note_mod_item($key, &item);
            route_choice::note_mod_item($key, &item);
            match_builds::note_mod_item($key, &item);
            strategy_ui::note_final_item($key);
            patches::note_mod_item($key, &item, build);
            perf::timed($key, item, build)
        }};
    }

    // Tier 1
    reg.add_item(configured!("arcane_crystal" => AmplifyingTome));
    reg.add_item(configured!("boots" => Boots));
    reg.add_item(configured!("dagger" => Dagger));
    reg.add_item(configured!("glowing_mote" => GlowingMote));
    reg.add_item(configured!("hunters_machete" => HuntersMachete));
    reg.add_item(configured!("hunters_talisman" => HuntersTalisman));
    reg.add_item(configured!("ironsword" => LongSword));
    reg.add_item(configured!("mystic_cloak" => NullMagicMantle));
    reg.add_item(configured!("rejuvenation_bead" => RejuvenationBead));
    reg.add_item(configured!("steel_armor" => ClothArmor));
    reg.add_item(configured!("vital_orb" => RubyCrystal));
    reg.add_item(configured!("world_atlas" => WorldAtlas, shared_riches));

    // Tier 2
    reg.add_item(configured!("executioners_calling" => ExecutionersCalling));
    reg.add_item(configured!("fated_ashes" => FatedAshes));
    reg.add_item(configured!("gatekeepers_armor" => ChainVest));
    reg.add_item(configured!("hardened_heart" => Kindlegem));
    reg.add_item(configured!("night_hood" => NegatronCloak));
    reg.add_item(configured!("oblivion_orb" => OblivionOrb));
    reg.add_item(configured!("runic_compass" => RunicCompass, shared_riches));
    reg.add_item(configured!("sheen" => Sheen, spellblade));
    reg.add_item(configured!("soldiers_longsword" => Pickaxe));
    reg.add_item(configured!("spirit_crystal" => BlastingWand));
    reg.add_item(configured!("wind_dagger" => RecurveBow));

    // Tier 3
    reg.add_item(configured!("aegis_of_the_legion" => AegisOfTheLegion));
    reg.add_item(configured!("bamis_cinder" => BamisCinder, immolate));
    reg.add_item(configured!("bandleglass_mirror" => BandleglassMirror));
    reg.add_item(configured!("berserkers_greaves" => BerserkersGreaves, boots));
    reg.add_item(configured!("bf_sword" => BFSword));
    reg.add_item(configured!("black_knights_heavy_plate" => BrambleVest));
    reg.add_item(configured!("blighting_jewel" => BlightingJewel));
    reg.add_item(configured!("boots_of_swiftness" => BootsOfSwiftness, boots));
    reg.add_item(configured!("catalyst_of_aeons" => CatalystOfAeons));
    reg.add_item(configured!("caulfields_warhammer" => CaulfieldsWarhammer));
    reg.add_item(configured!("dusk_raven" => SpectresCowl));
    reg.add_item(configured!("forbidden_idol" => ForbiddenIdol));
    reg.add_item(configured!("glacial_buckler" => GlacialBuckler));
    reg.add_item(configured!("gluttonous_greaves" => GluttonousGreaves, boots));
    reg.add_item(configured!("haunting_guise" => HauntingGuise));
    reg.add_item(configured!("hearthbound_axe" => HearthboundAxe));
    reg.add_item(configured!("hextech_alternator" => HextechAlternator));
    reg.add_item(configured!("ionian_boots_of_lucidity" => IonianBootsOfLucidity, boots));
    reg.add_item(configured!("last_whisper" => LastWhisper));
    reg.add_item(configured!("madreds_razors" => MadredsRazors));
    reg.add_item(configured!("mercurys_treads" => MercurysTreads, boots));
    reg.add_item(configured!("needlessly_large_rod" => NeedlesslyLargeRod));
    reg.add_item(configured!("noonquiver" => Noonquiver));
    reg.add_item(configured!("phage" => Phage));
    reg.add_item(configured!("philosophers_medallion" => PhilosophersMedallion));
    reg.add_item(configured!("plated_steelcaps" => PlatedSteelcaps, boots));
    reg.add_item(configured!("ring_of_reincarnation" => GiantsBelt));
    reg.add_item(configured!("ruinous_blade" => VampiricScepter));
    reg.add_item(configured!("scouts_slingshot" => ScoutsSlingshot));
    reg.add_item(configured!("seekers_armguard" => SeekersArmguard));
    reg.add_item(configured!("serrated_dirk" => SerratedDirk));
    reg.add_item(configured!("sorcerers_shoes" => SorcerersShoes, boots));
    reg.add_item(configured!("spirit_stone" => SpiritStone));
    reg.add_item(configured!("staff_of_rapture" => LostChapter));
    reg.add_item(configured!("steel_sigil" => SteelSigil));
    reg.add_item(configured!("tiamat" => Tiamat));
    reg.add_item(configured!("twin_stormblade" => Zeal));
    reg.add_item(configured!("verdant_barrier" => VerdantBarrier));
    reg.add_item(configured!("winged_moonplate" => WingedMoonplate));

    // Tier 4
    reg.add_item(configured!("abyssal_mask" => AbyssalMask));
    reg.add_item(configured!("angels_fang" => LudensTempest));
    reg.add_item(configured!("ardent_censer" => ArdentCenser));
    reg.add_item(configured!("atmas_reckoning" => AtmasReckoning, passive_crit));
    reg.add_item(configured!("axiom_arc" => AxiomArc));
    reg.add_item(configured!("bandlepipes" => Bandlepipes));
    reg.add_item(configured!("banshees_veil" => BansheesVeil));
    reg.add_item(configured!("bastionbreaker" => Bastionbreaker));
    reg.add_item(configured!("black_cleaver" => BlackCleaver));
    reg.add_item(configured!("blackfire_torch" => BlackfireTorch));
    reg.add_item(configured!("blade_of_the_ruined_king" => BladeOfTheRuinedKing));
    reg.add_item(configured!("bloodletters_curse" => BloodlettersCurse));
    reg.add_item(configured!("bloodsong" => Bloodsong, shared_riches, spellblade));
    reg.add_item(configured!("celestial_opposition" => CelestialOpposition, shared_riches));
    reg.add_item(configured!("chempunk_chainsword" => ChempunkChainsword));
    reg.add_item(configured!("chemtech_putrifier" => ChemtechPutrifier));
    reg.add_item(configured!("cloak_of_starry_night" => CloakOfStarryNight));
    reg.add_item(configured!("collector" => Collector));
    reg.add_item(configured!("conquerors_greatsword" => Bloodthirster));
    reg.add_item(configured!("cosmic_drive" => CosmicDrive));
    reg.add_item(configured!("cryptbloom" => Cryptbloom));
    reg.add_item(configured!("dawncore" => Dawncore));
    reg.add_item(configured!("dead_mans_plate" => DeadMansPlate));
    reg.add_item(configured!("deathblade" => DeathBlade));
    reg.add_item(configured!("deaths_dance" => DeathsDance));
    reg.add_item(configured!("diamond_tipped_spear" => DiamondTippedSpear));
    reg.add_item(configured!("dream_maker" => DreamMaker, shared_riches));
    reg.add_item(configured!("dusk_and_dawn" => DuskAndDawn, spellblade));
    reg.add_item(configured!("echoes_of_helia" => EchoesOfHelia));
    reg.add_item(configured!("eclipse" => Eclipse));
    reg.add_item(configured!("edge_of_night" => EdgeOfNight));
    reg.add_item(configured!("endless_hunger" => EndlessHunger));
    reg.add_item(configured!("essence_reaver" => EssenceReaver, spellblade));
    reg.add_item(configured!("eternal_iron_plate" => ShieldOfMoltenStone));
    reg.add_item(configured!("experimental_hexplate" => ExperimentalHexplate));
    reg.add_item(configured!("feral_flare" => FeralFlare));
    reg.add_item(configured!("fiendhunter_bolts" => FiendhunterBolts));
    reg.add_item(configured!("force_of_nature" => ForceOfNature));
    reg.add_item(configured!("frozen_heart" => FrozenHeart));
    reg.add_item(configured!("frozen_mallet" => FrozenMallet));
    reg.add_item(configured!("grezs_spectral_lantern" => GrezsSpectralLantern));
    reg.add_item(configured!("guardian_angel" => GuardianAngel));
    reg.add_item(configured!("guinsoos_rageblade" => GuinsoosRageblade));
    reg.add_item(configured!("hamstringer" => Hamstringer));
    reg.add_item(configured!("heartsteel" => Heartsteel));
    reg.add_item(configured!("hexoptics_c44" => HexopticsC44));
    reg.add_item(configured!("hextech_gunblade" => HextechGunblade));
    reg.add_item(configured!("hollow_radiance" => HollowRadiance, immolate));
    reg.add_item(configured!("horizon_focus" => HorizonFocus));
    reg.add_item(configured!("hourglass_of_eternity" => SunfireCape, immolate));
    reg.add_item(configured!("hubris" => Hubris));
    reg.add_item(configured!("hullbreaker" => Hullbreaker));
    reg.add_item(configured!("iceborn_gauntlet" => IcebornGauntlet, spellblade));
    reg.add_item(configured!("immortal_shieldbow" => ImmortalShieldbow));
    reg.add_item(configured!("imperial_mandate" => ImperialMandate));
    reg.add_item(configured!("infinity_edge" => InfinityEdge));
    reg.add_item(configured!("jaksho_the_protean" => JakshoTheProtean));
    reg.add_item(configured!("kaenic_rookern" => KaenicRookern));
    reg.add_item(configured!("knights_vow" => KnightsVow));
    reg.add_item(configured!("kraken_slayer" => KrakenSlayer));
    reg.add_item(configured!("liandrys_torment" => LiandrysTorment));
    reg.add_item(configured!("lich_bane" => LichBane, spellblade));
    reg.add_item(configured!("locket_of_the_iron_solari" => LocketOfTheIronSolari));
    reg.add_item(configured!("lord_dominiks_regards" => LordDominiksRegards));
    reg.add_item(configured!("malignance" => Malignance));
    reg.add_item(configured!("maw_of_malmortius" => MawOfMalmortius));
    reg.add_item(configured!("mercurial_scimitar" => MercurialScimitar));
    reg.add_item(configured!("mikaels_blessing" => MikaelsBlessing));
    reg.add_item(configured!("mirage_blade" => MirageBlade));
    reg.add_item(configured!("moonstone_renewer" => MoonstoneRenewer));
    reg.add_item(configured!("morellonomicon" => Morellonomicon));
    reg.add_item(configured!("mortal_reminder" => MortalReminder));
    reg.add_item(configured!("nashors_tooth" => NashorsTooth));
    reg.add_item(configured!("navori_flickerblade" => NavoriFlickerblade));
    reg.add_item(configured!("night_harvester" => NightHarvester));
    reg.add_item(configured!("opportunity" => Opportunity));
    reg.add_item(configured!("overlords_bloodmail" => OverlordsBloodmail));
    reg.add_item(configured!("philosophers_stone" => PhilosophersStone));
    reg.add_item(configured!("profane_hydra" => ProfaneHydra));
    reg.add_item(configured!("protectors_vow" => ProtectorsVow));
    reg.add_item(configured!("protoplasm_harness" => ProtoplasmHarness));
    reg.add_item(configured!("rabadons_deathcap" => RabadonsDeathcap));
    reg.add_item(configured!("randuins_omen" => RanduinsOmen));
    reg.add_item(configured!("rapid_firecannon" => RapidFirecannon));
    reg.add_item(configured!("ravenous_hydra" => RavenousHydra));
    reg.add_item(configured!("riftmaker" => Riftmaker));
    reg.add_item(configured!("rite_of_ruin" => RiteOfRuin, passive_crit));
    reg.add_item(configured!("rod_of_ages" => RodOfAges));
    reg.add_item(configured!("runaans_hurricane" => RunaansHurricane));
    reg.add_item(configured!("rylais_crystal_scepter" => RylaisCrystalScepter));
    reg.add_item(configured!("serpents_fang" => SerpentsFang));
    reg.add_item(configured!("seryldas_grudge" => SeryldasGrudge));
    reg.add_item(configured!("shadowflame" => Shadowflame));
    reg.add_item(configured!("shurelyas_battlesong" => ShurelyasBattlesong));
    reg.add_item(configured!("solstice_sleigh" => SolsticeSleigh, shared_riches));
    reg.add_item(configured!("souls_edge" => DragonsClaw));
    reg.add_item(configured!("spear_of_shojin" => SpearOfShojin));
    reg.add_item(configured!("spirit_visage" => SpiritVisage));
    reg.add_item(configured!("staff_of_flowing_water" => StaffOfFlowingWater));
    reg.add_item(configured!("statikk_shiv" => StatikkShiv));
    reg.add_item(configured!("steraks_gage" => SteraksGage));
    reg.add_item(configured!("stormrazor" => Stormrazor));
    reg.add_item(configured!("stormsurge" => Stormsurge));
    reg.add_item(configured!("stridebreaker" => Stridebreaker));
    reg.add_item(configured!("sundered_sky" => SunderedSky));
    reg.add_item(configured!("sword_of_blossoming_dawn" => SwordOfBlossomingDawn));
    reg.add_item(configured!("terminus" => Terminus));
    reg.add_item(configured!("thornmail" => Thornmail));
    reg.add_item(configured!("thunderclaw" => PhantomDancer));
    reg.add_item(configured!("titanic_hydra" => TitanicHydra));
    reg.add_item(configured!("trinity_force" => TrinityForce, spellblade));
    reg.add_item(configured!("unending_despair" => UnendingDespair));
    reg.add_item(configured!("void_staff" => VoidStaff));
    reg.add_item(configured!("voltaic_cyclosword" => VoltaicCyclosword));
    reg.add_item(configured!("warmogs_armor" => WarmogsArmor));
    reg.add_item(configured!("zzrot_portal" => ZzrotPortal));
    reg.add_item(configured!("wits_end" => WitsEnd));
    reg.add_item(configured!("youmuus_ghostblade" => YoumuusGhostblade));
    reg.add_item(configured!("yun_tal_wildarrows" => YunTalWildarrows, passive_crit));
    reg.add_item(configured!("zazzaks_realmspike" => ZazzaksRealmspike, shared_riches));
    reg.add_item(configured!("zekes_herald" => ZekesHerald));
    reg.add_item(configured!("zhonyas_hourglass" => ZhonyasHourglass));

    // Tier 5
    reg.add_item(configured_radiant!("giants_horn_shard" => SunfireCape, immolate));
    reg.add_item(configured_radiant!("impregnable_fortress" => ShieldOfMoltenStone));
    reg.add_item(configured_radiant!("prophet_of_the_abyss" => LudensTempest));
    reg.add_item(configured_radiant!("radiant_abyssal_mask" => AbyssalMask));
    reg.add_item(configured_radiant!("radiant_ardent_censer" => ArdentCenser));
    reg.add_item(configured_radiant!("radiant_atmas_reckoning" => AtmasReckoning, passive_crit));
    reg.add_item(configured_radiant!("radiant_axiom_arc" => AxiomArc));
    reg.add_item(configured_radiant!("radiant_bandlepipes" => Bandlepipes));
    reg.add_item(configured_radiant!("radiant_banshees_veil" => BansheesVeil));
    reg.add_item(configured_radiant!("radiant_bastionbreaker" => Bastionbreaker));
    reg.add_item(configured_radiant!("radiant_black_cleaver" => BlackCleaver));
    reg.add_item(configured_radiant!("radiant_blackfire_torch" => BlackfireTorch));
    reg.add_item(configured_radiant!("radiant_blade_of_the_ruined_king" => BladeOfTheRuinedKing));
    reg.add_item(configured_radiant!("radiant_bloodletters_curse" => BloodlettersCurse));
    reg.add_item(configured_radiant!("radiant_bloodsong" => Bloodsong, shared_riches, spellblade));
    reg.add_item(
        configured_radiant!("radiant_celestial_opposition" => CelestialOpposition, shared_riches),
    );
    reg.add_item(configured_radiant!("radiant_chempunk_chainsword" => ChempunkChainsword));
    reg.add_item(configured_radiant!("radiant_chemtech_putrifier" => ChemtechPutrifier));
    reg.add_item(configured_radiant!("radiant_cloak_of_starry_night" => CloakOfStarryNight));
    reg.add_item(configured_radiant!("radiant_collector" => Collector));
    reg.add_item(configured_radiant!("radiant_cosmic_drive" => CosmicDrive));
    reg.add_item(configured_radiant!("radiant_cryptbloom" => Cryptbloom));
    reg.add_item(configured_radiant!("radiant_dawncore" => Dawncore));
    reg.add_item(configured_radiant!("radiant_dead_mans_plate" => DeadMansPlate));
    reg.add_item(configured_radiant!("radiant_deathblade" => DeathBlade));
    reg.add_item(configured_radiant!("radiant_deaths_dance" => DeathsDance));
    reg.add_item(configured_radiant!("radiant_diamond_tipped_spear" => DiamondTippedSpear));
    reg.add_item(configured_radiant!("radiant_dream_maker" => DreamMaker, shared_riches));
    reg.add_item(configured_radiant!("radiant_dusk_and_dawn" => DuskAndDawn, spellblade));
    reg.add_item(configured_radiant!("radiant_echoes_of_helia" => EchoesOfHelia));
    reg.add_item(configured_radiant!("radiant_eclipse" => Eclipse));
    reg.add_item(configured_radiant!("radiant_edge_of_night" => EdgeOfNight));
    reg.add_item(configured_radiant!("radiant_endless_hunger" => EndlessHunger));
    reg.add_item(configured_radiant!("radiant_essence_reaver" => EssenceReaver, spellblade));
    reg.add_item(configured_radiant!("radiant_experimental_hexplate" => ExperimentalHexplate));
    reg.add_item(configured_radiant!("radiant_feral_flare" => FeralFlare));
    reg.add_item(configured_radiant!("radiant_fiendhunter_bolts" => FiendhunterBolts));
    reg.add_item(configured_radiant!("radiant_force_of_nature" => ForceOfNature));
    reg.add_item(configured_radiant!("radiant_frozen_heart" => FrozenHeart));
    reg.add_item(configured_radiant!("radiant_frozen_mallet" => FrozenMallet));
    reg.add_item(configured_radiant!("radiant_grezs_spectral_lantern" => GrezsSpectralLantern));
    reg.add_item(configured_radiant!("radiant_guardian_angel" => GuardianAngel));
    reg.add_item(configured_radiant!("radiant_guinsoos_rageblade" => GuinsoosRageblade));
    reg.add_item(configured_radiant!("radiant_hamstringer" => Hamstringer));
    reg.add_item(configured_radiant!("radiant_heartsteel" => Heartsteel));
    reg.add_item(configured_radiant!("radiant_hexoptics_c44" => HexopticsC44));
    reg.add_item(configured_radiant!("radiant_hextech_gunblade" => HextechGunblade));
    reg.add_item(configured_radiant!("radiant_hollow_radiance" => HollowRadiance, immolate));
    reg.add_item(configured_radiant!("radiant_horizon_focus" => HorizonFocus));
    reg.add_item(configured_radiant!("radiant_hubris" => Hubris));
    reg.add_item(configured_radiant!("radiant_hullbreaker" => Hullbreaker));
    reg.add_item(configured_radiant!("radiant_iceborn_gauntlet" => IcebornGauntlet, spellblade));
    reg.add_item(configured_radiant!("radiant_immortal_shieldbow" => ImmortalShieldbow));
    reg.add_item(configured_radiant!("radiant_imperial_mandate" => ImperialMandate));
    reg.add_item(configured_radiant!("radiant_infinity_edge" => InfinityEdge));
    reg.add_item(configured_radiant!("radiant_jaksho_the_protean" => JakshoTheProtean));
    reg.add_item(configured_radiant!("radiant_kaenic_rookern" => KaenicRookern));
    reg.add_item(configured_radiant!("radiant_knights_vow" => KnightsVow));
    reg.add_item(configured_radiant!("radiant_kraken_slayer" => KrakenSlayer));
    reg.add_item(configured_radiant!("radiant_liandrys_torment" => LiandrysTorment));
    reg.add_item(configured_radiant!("radiant_lich_bane" => LichBane, spellblade));
    reg.add_item(configured_radiant!("radiant_locket_of_the_iron_solari" => LocketOfTheIronSolari));
    reg.add_item(configured_radiant!("radiant_lord_dominiks_regards" => LordDominiksRegards));
    reg.add_item(configured_radiant!("radiant_malignance" => Malignance));
    reg.add_item(configured_radiant!("radiant_maw_of_malmortius" => MawOfMalmortius));
    reg.add_item(configured_radiant!("radiant_mercurial_scimitar" => MercurialScimitar));
    reg.add_item(configured_radiant!("radiant_mikaels_blessing" => MikaelsBlessing));
    reg.add_item(configured_radiant!("radiant_mirage_blade" => MirageBlade));
    reg.add_item(configured_radiant!("radiant_moonstone_renewer" => MoonstoneRenewer));
    reg.add_item(configured_radiant!("radiant_morellonomicon" => Morellonomicon));
    reg.add_item(configured_radiant!("radiant_mortal_reminder" => MortalReminder));
    reg.add_item(configured_radiant!("radiant_nashors_tooth" => NashorsTooth));
    reg.add_item(configured_radiant!("radiant_navori_flickerblade" => NavoriFlickerblade));
    reg.add_item(configured_radiant!("radiant_night_harvester" => NightHarvester));
    reg.add_item(configured_radiant!("radiant_opportunity" => Opportunity));
    reg.add_item(configured_radiant!("radiant_overlords_bloodmail" => OverlordsBloodmail));
    reg.add_item(configured_radiant!("radiant_philosophers_stone" => PhilosophersStone));
    reg.add_item(configured_radiant!("radiant_profane_hydra" => ProfaneHydra));
    reg.add_item(configured_radiant!("radiant_protectors_vow" => ProtectorsVow));
    reg.add_item(configured_radiant!("radiant_protoplasm_harness" => ProtoplasmHarness));
    reg.add_item(configured_radiant!("radiant_rabadons_deathcap" => RabadonsDeathcap));
    reg.add_item(configured_radiant!("radiant_randuins_omen" => RanduinsOmen));
    reg.add_item(configured_radiant!("radiant_rapid_firecannon" => RapidFirecannon));
    reg.add_item(configured_radiant!("radiant_ravenous_hydra" => RavenousHydra));
    reg.add_item(configured_radiant!("radiant_riftmaker" => Riftmaker));
    reg.add_item(configured_radiant!("radiant_rite_of_ruin" => RiteOfRuin, passive_crit));
    reg.add_item(configured_radiant!("radiant_rod_of_ages" => RodOfAges));
    reg.add_item(configured_radiant!("radiant_runaans_hurricane" => RunaansHurricane));
    reg.add_item(configured_radiant!("radiant_rylais_crystal_scepter" => RylaisCrystalScepter));
    reg.add_item(configured_radiant!("radiant_serpents_fang" => SerpentsFang));
    reg.add_item(configured_radiant!("radiant_seryldas_grudge" => SeryldasGrudge));
    reg.add_item(configured_radiant!("radiant_shadowflame" => Shadowflame));
    reg.add_item(configured_radiant!("radiant_shurelyas_battlesong" => ShurelyasBattlesong));
    reg.add_item(configured_radiant!("radiant_solstice_sleigh" => SolsticeSleigh, shared_riches));
    reg.add_item(configured_radiant!("radiant_spear_of_shojin" => SpearOfShojin));
    reg.add_item(configured_radiant!("radiant_spirit_visage" => SpiritVisage));
    reg.add_item(configured_radiant!("radiant_staff_of_flowing_water" => StaffOfFlowingWater));
    reg.add_item(configured_radiant!("radiant_statikk_shiv" => StatikkShiv));
    reg.add_item(configured_radiant!("radiant_steraks_gage" => SteraksGage));
    reg.add_item(configured_radiant!("radiant_stormrazor" => Stormrazor));
    reg.add_item(configured_radiant!("radiant_stormsurge" => Stormsurge));
    reg.add_item(configured_radiant!("radiant_stridebreaker" => Stridebreaker));
    reg.add_item(configured_radiant!("radiant_sundered_sky" => SunderedSky));
    reg.add_item(configured_radiant!("radiant_sword_of_blossoming_dawn" => SwordOfBlossomingDawn));
    reg.add_item(configured_radiant!("radiant_terminus" => Terminus));
    reg.add_item(configured_radiant!("radiant_thornmail" => Thornmail));
    reg.add_item(configured_radiant!("radiant_titanic_hydra" => TitanicHydra));
    reg.add_item(configured_radiant!("radiant_trinity_force" => TrinityForce, spellblade));
    reg.add_item(configured_radiant!("radiant_unending_despair" => UnendingDespair));
    reg.add_item(configured_radiant!("radiant_void_staff" => VoidStaff));
    reg.add_item(configured_radiant!("radiant_voltaic_cyclosword" => VoltaicCyclosword));
    reg.add_item(configured_radiant!("radiant_warmogs_armor" => WarmogsArmor));
    reg.add_item(configured_radiant!("radiant_zzrot_portal" => ZzrotPortal));
    reg.add_item(configured_radiant!("radiant_wits_end" => WitsEnd));
    reg.add_item(configured_radiant!("radiant_youmuus_ghostblade" => YoumuusGhostblade));
    reg.add_item(
        configured_radiant!("radiant_yun_tal_wildarrows" => YunTalWildarrows, passive_crit),
    );
    reg.add_item(
        configured_radiant!("radiant_zazzaks_realmspike" => ZazzaksRealmspike, shared_riches),
    );
    reg.add_item(configured_radiant!("radiant_zekes_herald" => ZekesHerald));
    reg.add_item(configured_radiant!("radiant_zhonyas_hourglass" => ZhonyasHourglass));
    reg.add_item(configured_radiant!("storm_sovereign" => PhantomDancer));
    reg.add_item(configured_radiant!("veil_of_annihilation" => DragonsClaw));
    reg.add_item(configured_radiant!("warlords_final_judgement" => Bloodthirster));

    // What item projectiles run when they land. Runaan's Hurricane and Statikk
    // Shiv register one per tier, so each tier's projectiles carry that tier's
    // configured damage.
    for runaans in [
        configs
            .get("runaans_hurricane")
            .map(RunaansHurricane::with_config)
            .unwrap_or_default(),
        configs
            .get("radiant_runaans_hurricane")
            .map(RunaansHurricane::radiant_with_config)
            .unwrap_or_else(RunaansHurricane::radiant),
    ] {
        reg.add_native_effect(runaans.bolt_hit_name(), runaans.bolt_hit());
    }
    for shiv in [
        configs
            .get("statikk_shiv")
            .map(StatikkShiv::with_config)
            .unwrap_or_default(),
        configs
            .get("radiant_statikk_shiv")
            .map(StatikkShiv::radiant_with_config)
            .unwrap_or_else(StatikkShiv::radiant),
    ] {
        reg.add_native_effect(shiv.spark_hit_name(), shiv.spark_hit());
    }
    // Titanic Hydra's Cleave wedge is only a picture, so both tiers share
    // one effect that does nothing.
    reg.add_native_effect(TitanicHydra::WAVE_HIT, TitanicWave);
    // Moonstone Renewer's wisp is only a picture too: the chained heal has
    // landed by the time it flies.
    reg.add_native_effect(MoonstoneRenewer::WISP_HIT, MoonstoneWisp);
    // Hextech Gunblade's Lightning Bolt beam is only a picture as well.
    reg.add_native_effect(GunbladeBeam::HIT, GunbladeBeam);
    // Sword of Blossoming Dawn's wisp carries Peppermint's heal to the ally,
    // each tier with its own numbers.
    for sword in [
        configs
            .get("sword_of_blossoming_dawn")
            .map(SwordOfBlossomingDawn::with_config)
            .unwrap_or_default(),
        configs
            .get("radiant_sword_of_blossoming_dawn")
            .map(SwordOfBlossomingDawn::radiant_with_config)
            .unwrap_or_else(SwordOfBlossomingDawn::radiant),
    ] {
        reg.add_native_effect(sword.wisp_hit_name(), sword.wisp_hit());
    }

    // `item-builds.json` hook
    reg.add_item_build_hook(item_build_hook::ConfiguredBuilds);

    // The match hook: end-of-match item capture and Shared Riches, which an
    // item's own `update` cannot pay to a dead carrier.
    reg.set_match_hook(hooks::match_hook::MatchHooks { riches });
    reg.set_server_extension(NativeTapExtension);

    // in-game build picker
    reg.set_extension(strategy_ui::StrategyPicker);

    host.log(
        LogLevel::Info,
        &format!(
            "riot_items_tfm2: registered items, config entries={}",
            configs.len()
        ),
    );

    reg
}

declare_stable_mod!(init);
