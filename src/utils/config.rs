use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

#[derive(Deserialize, Default)]
pub struct ItemConfig {
    pub price: Option<usize>,
    pub hp: Option<i32>,
    pub hp_regen: Option<i32>,
    pub attack: Option<i32>,
    pub attack_mult: Option<i32>,
    pub magic_power: Option<i32>,
    pub magic_power_mult: Option<i32>,
    pub adaptive_force: Option<i32>,
    pub crit_chance: Option<i32>,
    pub attack_speed_mult: Option<i32>,
    pub move_speed_mult: Option<i32>,
    pub defence: Option<i32>,
    pub magic_resistance: Option<i32>,
    pub magic_resistance_mult: Option<i32>,
    pub toughness: Option<usize>,
    pub defence_penetration: Option<usize>,
    pub magic_resistance_penetration: Option<usize>,
    pub skill_cooldown_mult: Option<i32>,
    pub ult_cooldown_mult: Option<i32>,
    pub skill_damaged_reduce: Option<usize>,
    pub base_attack_damaged_reduce: Option<usize>,
    pub vamp: Option<i32>,

    pub effect_adaptive_force: Option<i32>,
    pub effect_vamp: Option<i32>,
    pub effect_move_speed_mult: Option<i32>,
    pub effect_duration_seconds: Option<f64>,
    pub effect_heal_reduce: Option<usize>,
    pub effect_minion_damage_cap: Option<usize>,
    pub effect_ap_percent_damage: Option<f64>,
    pub effect_ad_percent_damage: Option<f64>,
    pub effect_crit_percent_damage: Option<f64>,
    pub effect_bonus_flat_damage: Option<usize>,
    pub effect_min_bonus_damage: Option<usize>,
    pub effect_max_bonus_damage: Option<usize>,
    pub effect_bonus_magic_damage: Option<usize>,
    pub effect_stack_magic_damage: Option<usize>,
    pub effect_stack_percent_damage: Option<f64>,
    pub effect_hp_percent_damage: Option<f64>,
    pub effect_enemy_max_hp_damage: Option<usize>,
    pub effect_caster_hp_percent_damage: Option<f64>,
    pub effect_caster_hp_percent_power: Option<f64>,
    pub effect_caster_hp_percent_attack: Option<f64>,
    pub effect_caster_defence_percent_hp: Option<f64>,
    pub effect_caster_defence_percent_damage: Option<f64>,
    pub effect_armor_pen_per_stack: Option<usize>,
    pub effect_magic_pen_per_stack: Option<usize>,
    pub effect_slow_amount: Option<i32>,
    pub effect_attack_speed_mult: Option<i32>,
    pub effect_attack_speed_reduce: Option<i32>,
    pub effect_damaged_amplify: Option<usize>,
    pub effect_lethality: Option<usize>,
    pub effect_bonus_lethality: Option<usize>,
    pub effect_bonus_move_speed_mult: Option<i32>,
    pub effect_heal_shield_power: Option<f64>,
    pub effect_stack_heal_shield_power: Option<f64>,
    pub effect_haste_per_stack: Option<usize>,
    pub effect_bonus_defence: Option<i32>,
    pub effect_bonus_magic_resistance: Option<i32>,
    pub effect_skill_damaged_reduce: Option<usize>,
    pub effect_magic_resistance_per_reduce: Option<usize>,
    pub effect_max_skill_damaged_reduce: Option<usize>,
    pub effect_bonus_hp_regen: Option<i32>,
    pub effect_minion_percent: Option<f64>,
    pub effect_stacks_per_second: Option<usize>,
    pub effect_move_speed_per_stack: Option<f64>,
    pub effect_out_of_combat_seconds: Option<f64>,
    pub effect_bonus_flat_attack: Option<i32>,
    pub effect_stack_attack: Option<i32>,
    pub effect_stack_attack_mult: Option<i32>,
    pub effect_stack_attack_speed_mult: Option<i32>,
    pub effect_stack_crit_chance: Option<i32>,
    pub effect_flurry_attack_speed_mult: Option<i32>,
    pub effect_stack_defence_mult: Option<i32>,
    pub effect_defence_mult: Option<i32>,
    pub effect_stack_hp_mult: Option<i32>,
    pub effect_stack_magic_power: Option<i32>,
    pub effect_stack_magic_power_mult: Option<i32>,
    pub effect_stack_magic_resistance_mult: Option<i32>,
    pub effect_damage_conversion: Option<f64>,
    pub effect_min_stacks: Option<usize>,
    pub effect_max_stacks: Option<usize>,
    pub effect_hp_per_stack: Option<usize>,
    pub effect_bonus_flat_hp: Option<i32>,
    pub effect_hp_percent_boost: Option<f64>,
    pub effect_hp_percent_threshold: Option<f64>,
    pub effect_bonus_damage_when_low: Option<f64>,
    pub effect_bonus_hp_percent_of_damage: Option<f64>,
    pub effect_cooldown_seconds: Option<f64>,
    pub effect_delay_seconds: Option<f64>,
    pub effect_shield_seconds: Option<f64>,
    pub effect_heal_interval_seconds: Option<f64>,
    pub effect_heal_duration_seconds: Option<f64>,
    pub effect_charge_seconds: Option<f64>,
    pub effect_bonus_flat_shield: Option<usize>,
    pub effect_ad_percent_shield: Option<f64>,
    pub effect_caster_hp_percent_shield: Option<f64>,
    pub effect_heal_mult: Option<f64>,
    pub effect_bonus_flat_heal: Option<i32>,
    pub effect_min_heal: Option<usize>,
    pub effect_max_heal: Option<usize>,
    pub effect_ad_percent_heal: Option<f64>,
    pub effect_ap_percent_heal: Option<f64>,
    pub effect_caster_hp_percent_heal: Option<f64>,
    pub effect_caster_ap_percent_heal: Option<f64>,
    pub effect_crit_damage_percent_heal: Option<f64>,
    pub effect_crit_damage_bonus: Option<i32>,
    pub effect_delayed_damage_percent: Option<f64>,
    pub effect_burn_hp_percent_cap: Option<f64>,
    pub effect_kill_heal_missing_percent: Option<f64>,
    pub effect_percent_armor_shred: Option<i32>,
    pub effect_percent_mr_shred: Option<i32>,
    pub effect_bonus_gold: Option<usize>,
    pub effect_max_distance: Option<usize>,
    pub effect_melee_distance: Option<usize>,
    pub effect_bonus_range: Option<usize>,
    pub effect_ranged_percent: Option<f64>,
    pub effect_max_percent_bonus: Option<f64>,
    pub effect_percent_bonus_damage: Option<f64>,
    pub effect_min_shield: Option<usize>,
    pub effect_max_shield: Option<usize>,
    pub effect_ult_cooldown_mult: Option<i32>,
    pub effect_ult_cooldown_per_lethality: Option<f64>,
    pub effect_magic_power: Option<i32>,
    pub effect_skill_cooldown_mult: Option<i32>,
    pub effect_stack_defence: Option<f64>,
    pub effect_explosion_flat_damage: Option<usize>,
    pub effect_explosion_caster_hp_percent: Option<f64>,
    pub effect_explosion_distance: Option<usize>,
    pub effect_shockwave_ad_percent_damage: Option<f64>,
    pub effect_ad_percent_haste: Option<f64>,
    pub effect_max_targets: Option<usize>,
    pub effect_splash_caster_hp_percent: Option<f64>,
    pub effect_tower_ad_percent_damage: Option<f64>,
    pub effect_tower_caster_hp_percent_damage: Option<f64>,
    pub effect_minion_bonus_percent: Option<f64>,
    pub effect_size_per_thousand_hp: Option<f64>,
    pub effect_max_size_percent: Option<i32>,
    pub effect_heal_chain_percent: Option<f64>,
    pub effect_gold_interval_seconds: Option<f64>,
    pub effect_min_bonus_hp: Option<usize>,
    pub effect_max_bonus_hp: Option<usize>,
    pub effect_damaged_reduce: Option<usize>,
    pub effect_slow_seconds: Option<f64>,
    pub effect_growth_hp: Option<i32>,
    pub effect_growth_magic_power: Option<i32>,
    pub effect_growth_skill_cooldown_mult: Option<i32>,
    pub effect_growth_interval_seconds: Option<f64>,
    pub effect_max_growth_stacks: Option<usize>,
    pub effect_immobilize_stacks: Option<usize>,
    pub effect_remaining_cooldown_percent: Option<f64>,
    pub effect_burn_duration_seconds: Option<f64>,
    pub effect_burn_damage_cap: Option<usize>,
    pub effect_summon_interval_seconds: Option<f64>,
    pub effect_summon_duration_seconds: Option<f64>,
    pub effect_summon_decay_seconds: Option<f64>,
    pub effect_summon_stat_percent: Option<f64>,
}

// Overwrites the listed fields of an item with the config file's values,
// keeping the built-in default for every key the file omits:
//
// ```ignore
// fn configured(mut self, cfg: &ItemConfig) -> Self {
//     apply_config!(self, cfg, [price, attack, effect_duration_seconds]);
//     self
// }
// ```
#[macro_export]
macro_rules! apply_config {
    ($item:ident, $cfg:ident, [$($field:ident),* $(,)?]) => {
        $(
            if let Some(value) = $cfg.$field {
                $item.$field = value;
            }
        )*
    };
}

// The player's `config.json` beside the DLL, by item, and what in it could not
// be used, for the game's log. Read the way the tooltips and the game's own
// items read it (`patches::base::read_object`): a byte-order mark is ignored,
// and each number is taken on its own ([`usable_entry`]). The whole file was
// once dropped over a single bad number, leaving every item quietly at its
// defaults while the tooltips showed the player's numbers.
pub fn load() -> (HashMap<String, ItemConfig>, Vec<String>) {
    let path = dll_dir()
        .map(|d| d.join("config.json"))
        .unwrap_or_else(|| PathBuf::from("config.json"));
    // No file is the usual case: every item at its defaults.
    let Ok(text) = std::fs::read_to_string(&path) else {
        return (HashMap::new(), Vec::new());
    };
    let root = match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        Ok(Value::Object(root)) => root,
        Ok(_) => {
            return (
                HashMap::new(),
                vec!["config.json is not a JSON object, so every item keeps its defaults".into()],
            )
        }
        Err(error) => {
            return (
                HashMap::new(),
                vec![format!("config.json could not be read ({error}), so every item keeps its defaults")],
            )
        }
    };
    let mut items = HashMap::new();
    let mut skipped = Vec::new();
    for (key, entry) in root {
        let Value::Object(fields) = entry else {
            skipped.push(format!("{key} (not an object)"));
            continue;
        };
        let (kept, left_out) = usable_entry(fields);
        skipped.extend(left_out.into_iter().map(|field| format!("{key}.{field}")));
        // Every field kept reads on its own, so they read together.
        if let Ok(config) = serde_json::from_value::<ItemConfig>(Value::Object(kept)) {
            items.insert(key, config);
        }
    }
    (items, skipped)
}

// The fields of one `config.json` entry an [`ItemConfig`] can hold, and the
// names of those it cannot. A number goes in as written where it fits, else
// rounded to a whole number, half to even as the tooltips round it (`40.0`, or
// `40.5`, for a whole-number field). A field no item reads stays: the config
// ignores it.
pub(crate) fn usable_entry(
    fields: serde_json::Map<String, Value>,
) -> (serde_json::Map<String, Value>, Vec<String>) {
    let fits = |field: &str, value: &Value| {
        let mut one = serde_json::Map::new();
        one.insert(field.to_string(), value.clone());
        serde_json::from_value::<ItemConfig>(Value::Object(one)).is_ok()
    };
    let mut kept = serde_json::Map::new();
    let mut left_out = Vec::new();
    for (field, value) in fields {
        let usable = if fits(&field, &value) {
            Some(value)
        } else {
            value
                .as_f64()
                .filter(|number| number.is_finite())
                .map(|number| Value::from(number.round_ties_even() as i64))
                .filter(|whole| fits(&field, whole))
        };
        match usable {
            Some(value) => {
                kept.insert(field, value);
            }
            None => left_out.push(field),
        }
    }
    (kept, left_out)
}

pub(crate) fn mod_dir() -> PathBuf {
    dll_dir()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn dll_dir() -> Option<PathBuf> {
    static CACHED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    CACHED.get_or_init(resolve_dll_dir).clone()
}

fn resolve_dll_dir() -> Option<PathBuf> {
    // `GetModuleFileNameW` takes its module as an integer handle in
    // tactics/mod.rs and as a pointer here: the same call on 64-bit Windows.
    #[allow(clashing_extern_declarations)]
    extern "system" {
        fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, filename: *mut u16, size: u32) -> u32;
    }

    #[used]
    static ANCHOR: u8 = 0;
    let mut hmodule: *mut c_void = std::ptr::null_mut();
    // Flags 0x6 = FROM_ADDRESS | UNCHANGED_REFCOUNT
    let ok = unsafe { GetModuleHandleExW(0x6, &ANCHOR as *const u8 as *const u16, &mut hmodule) };
    if ok == 0 {
        return None;
    }

    let mut buf = [0u16; 32768];
    let len = unsafe { GetModuleFileNameW(hmodule, buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return None;
    }

    let os_str = OsString::from_wide(&buf[..len as usize]);
    std::path::Path::new(&os_str)
        .parent()
        .map(|p| p.to_path_buf())
}
