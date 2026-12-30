//! TEST BUILD (game 0.8.0-beta, 2026-12-05): every vanilla item taken out of
//! every item catalog the game builds. The mod registers its own copies of the
//! 30 classic items in their place (one file each under `items`), under the
//! same keys, so a classic key is taken out only where the game's own entry
//! sits, in the first [`CLASSIC_SLOTS`]; this mod's entry of that key, further
//! on with `mod_items`, stays. The 12 data items have no stand-ins.
//!
//! The catalog builder (`CATALOG_BUILDER_RVA`) is the game's one way from item
//! settings to a catalog: it boxes the 30 fields of `ItemSetting` (the classic
//! items, always all 30) and then every `mod_items` entry, which since 0.8.0
//! includes the game's own data items (`setting/<key>` assets, registered into
//! `mod_items` at load). It is called from 35 places: the match launcher, the
//! item-build route function, the result screen, and more. Its catalog comes
//! back through a hidden pointer in rcx as a `Vec` (`{cap, ptr, len}`) of
//! `(data, vtable)` pairs, written at its very end.
//!
//! The hook runs after it and compacts that `Vec` in place, keeping every entry
//! [`denied`] does not name. Removed items are leaked, not dropped: a
//! few dozen small objects per catalog, and no reliance on the game's allocator.
//! An entry whose key cannot be read is kept.

use std::sync::atomic::{AtomicU64, Ordering};

use super::{catalog_name_in, install_post_hook, safe_read_u64};

// Off switch for the whole test.
pub(super) const ENABLED: bool = true;

// The catalog builder: rcx = the `Vec` out, rdx = the item settings.
const CATALOG_BUILDER_RVA: usize = 0x20df890; // 0.8.1 (0.8.0: 0x20fa140, 0.8.0-beta: 0x212f580); 17159 bytes (0.8.0: 16773)
// The 8 pushes, an instruction boundary.
const CATALOG_BUILDER_ORIG_LEN: usize = 12;
// Its first 48 bytes, unique in .text: the pushes, `sub rsp,0x368`, the frame
// pointer and the xmm spills.
const CATALOG_BUILDER_SIG: [u8; 48] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0x68,
    0x03, 0x00, 0x00, 0x48, 0x8d, 0xac, 0x24, 0x80, 0x00, 0x00, 0x00, 0x44, 0x0f, 0x29, 0x85, 0xd0,
    0x02, 0x00, 0x00, 0x0f, 0x29, 0xbd, 0xc0, 0x02, 0x00, 0x00, 0x0f, 0x29, 0xb5, 0xb0, 0x02, 0x00,
];

// The game's data items (0.8.0-beta; the same 12 in 0.8.0 and 0.8.1), by their game keys. The 30 classic items
// come from `crate::item_catalog::GAME_ITEM_NAMES`.
const DATA_ITEMS: [&str; 12] = [
    "brand_of_condemnation",
    "plague_codex",
    "shattering_glaive",
    "frostbound_plate",
    "lifeward_mantle",
    "guardians_oath",
    "pilgrims_charm",
    "novices_candle",
    "acolytes_sigil",
    "high_priests_chalice",
    "war_banner",
    "sanctuary_lantern",
];

// The six tier-4 data items, each with the classic legendary it upgrades from
// (its `previous_tier` in the 0.8.0 bundle). Each one's stand-in is the
// Radiant over that legendary ([`stand_in`]).
const DATA_ITEM_LEGENDARIES: [(&str, &str); 6] = [
    ("brand_of_condemnation", "conquerors_greatsword"),
    ("plague_codex", "angels_fang"),
    ("shattering_glaive", "thunderclaw"),
    ("frostbound_plate", "eternal_iron_plate"),
    ("lifeward_mantle", "souls_edge"),
    ("guardians_oath", "hourglass_of_eternity"),
];

// Whether `key` is one of the game's data items, which no catalog keeps.
pub(super) fn is_data_item(key: &str) -> bool {
    DATA_ITEMS.contains(&key)
}

// What a build that still names a removed data item gets instead: the mod's
// Radiant (under the game's key, which the mod's copy keeps) over the
// legendary that item upgrades from. `None` for the support line, which has no
// counterpart; such a slot takes a fresh pick.
pub(super) fn stand_in(key: &str) -> Option<&'static str> {
    let &(_, legendary) = DATA_ITEM_LEGENDARIES.iter().find(|&&(item, _)| item == key)?;
    crate::item_catalog::GAME_RADIANTS
        .iter()
        .find(|&&(_, _, under)| under == legendary)
        .map(|&(_, radiant, _)| radiant)
}

// The builder boxes the 30 classic `ItemSetting` fields before any
// `mod_items` entry, so the game's classic items are the catalog's first 30.
const CLASSIC_SLOTS: u64 = 30;

// Catalogs longer than this are not ours to touch (a misread length).
const CATALOG_MAX: u64 = 4096;

static INSTALLED: AtomicU64 = AtomicU64::new(0); // 0 untried, 1 installed, 2 failed
static CATALOGS: AtomicU64 = AtomicU64::new(0); // catalogs filtered
static REMOVED: AtomicU64 = AtomicU64::new(0); // entries taken out, all catalogs

// Whether catalog entry `index`, of item `key`, is one of the game's: a data
// item anywhere, a classic item only in the game's own slots.
fn denied(index: u64, key: &str) -> bool {
    DATA_ITEMS.contains(&key) || (index < CLASSIC_SLOTS && is_classic(key))
}

// The catalog holds each item's inner `key`, which for the classic items is
// their `ItemSetting` field name except Long Sword's: field `iron_blade`, key
// `ironsword` (the only such item in 0.8.0-beta).
fn is_classic(key: &str) -> bool {
    key == "ironsword"
        || crate::item_catalog::GAME_ITEM_NAMES
            .iter()
            .any(|&(_, game)| game == key)
}

pub(super) fn install() {
    if !ENABLED || INSTALLED.load(Ordering::Relaxed) != 0 {
        return;
    }
    let r = unsafe {
        install_post_hook(
            CATALOG_BUILDER_RVA,
            CATALOG_BUILDER_ORIG_LEN,
            &CATALOG_BUILDER_SIG,
            filter as *const () as usize,
        )
    };
    INSTALLED.store(if r.is_ok() { 1 } else { 2 }, Ordering::Relaxed);
    crate::match_builds::log("vanilla.install", || {
        format!("catalog builder @ {CATALOG_BUILDER_RVA:#x}: {r:?}")
    });
}

// After the builder: `regs[0]` is the rcx it was entered with, the `Vec` it
// has just filled.
unsafe extern "win64" fn filter(regs: *mut u64, _stack: *const u64, _caller: u64) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if regs.is_null() {
            return;
        }
        let out = *regs as usize;
        if out < 0x10000 {
            return;
        }
        let (Some(ptr), Some(len)) = (safe_read_u64(out + 8), safe_read_u64(out + 0x10)) else {
            return;
        };
        let ptr = ptr as usize;
        if ptr < 0x10000 || len == 0 || len > CATALOG_MAX {
            return;
        }
        // In order: entry `i` is read before anything is written at or past
        // it, since `kept <= i`.
        let mut kept = 0usize;
        for i in 0..len {
            let keep = match catalog_name_in(ptr, len, i) {
                Some(key) => !denied(i, &key),
                None => true,
            };
            if keep {
                if kept != i as usize {
                    let src = (ptr + i as usize * 16) as *const [u64; 2];
                    let dst = (ptr + kept * 16) as *mut [u64; 2];
                    dst.write(src.read());
                }
                kept += 1;
            }
        }
        if kept as u64 != len {
            ((out + 0x10) as *mut u64).write(kept as u64);
            let catalogs = CATALOGS.fetch_add(1, Ordering::Relaxed) + 1;
            REMOVED.fetch_add(len - kept as u64, Ordering::Relaxed);
            // The first few catalogs only: the builder runs per match and more.
            if catalogs <= 3 {
                crate::match_builds::log("vanilla.filter", || {
                    format!("catalog of {len}: {} vanilla item(s) taken out, {kept} left", len - kept as u64)
                });
            }
        }
    }));
}
