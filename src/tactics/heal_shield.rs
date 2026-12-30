//! Heal and Shield Power inside the engine ([`crate::heal_shield_power`]): its
//! one heal function and its one add-shield function, detoured so a heal or
//! shield a carrier casts, on another unit or on itself, is raised by the
//! carrier's total before it lands. Regeneration and lifesteal are left alone
//! ([`cap_heal`]).
//!
//! Pinned to the game build like the rest of this half. Both were found through
//! the host's `SimVtableV1` (RVA 0x4317f40 in 0.7.1; not re-read for 0.7.2): its `heal` slot (39) calls
//! the heal function, which also serves every skill heal; the add-shield
//! function is the one the engine's Shield effect calls (the host's own
//! `entity_add_shield` pushes the layer itself, past it).

use std::sync::atomic::{AtomicU64, Ordering};

use super::{install_detour_generic, install_retry_due, safe_read_u64};
use crate::heal_shield_power;

// Off switch for both detours.
const ENABLED: bool = true;

// The heal: (game, world, counted, healer, target, amount, ..). It applies the
// target's healing reduction to `amount`, caps it at missing health and adds it.
const HEAL_RVA: usize = 0x1e0a7a0; // 0.8.1 (0.8.0: 0x1f3c360, 0.8.0-beta: 0x1c98280, 0.7.4: 0x1bd3fc0): 1072 bytes (0.8.0: 920), the same arguments
const HEAL_ORIG_LEN: usize = 12;
// push rbp, r15, r14, r13, r12, rsi, rdi, rbx
const HEAL_PROLOGUE: [u8; 12] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53,
];

// The add-shield: (unit, &shield). It drops a zero shield or one on a unit
// with `shield_gain_blocked` or `gladiator_duel`, else pushes the record onto
// the unit's layers.
const SHIELD_RVA: usize = 0x1e08d00; // 0.8.1 (0.8.0: 0x1f3adb0, 0.8.0-beta: 0x1c96cd0, 0.7.4: 0x1bd26d0)
const SHIELD_ORIG_LEN: usize = 13;
// push rbp, rsi, rdi, rbx; sub rsp,0x48; lea rbp,[rsp+0x40]
const SHIELD_PROLOGUE: [u8; 13] = [
    0x55, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48, 0x48, 0x8d, 0x6c, 0x24, 0x40,
];

// Where the capture stub saved the entry state ([`install_detour_generic`]):
// rcx, rdx, r8, r9 first, the return address at 10, then the caller's shadow
// space and its stack arguments from 15 on, written back when the stub returns.
const SAVED_RCX: usize = 0;
const SAVED_RDX: usize = 1;
const SAVED_R9: usize = 3;
const SAVED_RETURN: usize = 10;
const SAVED_ARG6: usize = 16;
const SAVED_ARG7: usize = 17;

// What the heal's callers tell apart (0.7.0 through 0.8.1). The byte argument is 1 on
// the engine's regeneration: a unit's HP regen and the in-base heal (both in
// its unit update, `entity.rs`) and the once-a-second heal-over-time effect,
// each a unit healing itself; it is 0 on every cast heal, the host's included.
// Giant's Horn Shard's once-a-second regen (`giants_horn_shard.rs`) is the one
// regeneration that passes 0, so it is told apart by where it returns to.
// Lifesteal and omnivamp are the damage function's one heal, the attacker on
// itself for its vamp share of the damage dealt; likewise by return address.
const REGEN_FLAG: u8 = 1;
const REGEN_RETURN_RVAS: [usize; 1] = [0x1bd3a93]; // 0.8.1: 0x1bd3990 +0x103 (0.8.0: 0x1ff01cc, 0.8.0-beta: 0x1a87e0c, 0.7.4: 0x163c979)
const VAMP_RETURN_RVA: usize = 0x18b0e9f; // 0.8.1: the damage fn 0x18afb20 +0x137f (0.8.0: 0x1bcd19c, 0.8.0-beta: 0x1b67fcc, 0.7.4: 0x19e57d7)

// The game object. 0.8.1 has two kinds, the second holding the first at +0x2c0
// (`super::PROVIDER_SEEDS`), so every field below is at one of two offsets;
// read off each kind's owner fn (world vtable +0x168: 0x1e73920, 0x1e57830)
// and unit fn (+0x218: 0x1e733b0, 0x1e51420). Through 0.8.0 there was one kind,
// with the same fields from 0x800 on.
struct GameLayout {
    // Units, `ENTITY_SIZE` bytes each, and their count.
    entities: usize,
    entity_count: usize,
    // The players, a pointer each, and beside them what a shield names its
    // caster by, one per player (`Option` at the record's start, from the
    // world's owner slot, which finds the player whose champion the caster is).
    players: usize,
    player_count: usize,
    shield_owners: usize,
    shield_owner_count: usize,
}

impl GameLayout {
    const fn at(base: usize) -> Self {
        Self {
            entities: base + 0xede8,
            entity_count: base + 0xedf0,
            players: base + 0xeec0,
            player_count: base + 0xeec8,
            shield_owners: base + 0xeef0,
            shield_owner_count: base + 0xeef8,
        }
    }

    // Whether `unit` is one of the units of the game at `game`, read this way.
    unsafe fn holds(&self, game: usize, unit: usize) -> bool {
        let (Some(units), Some(count)) =
            (read(game + self.entities), read(game + self.entity_count))
        else {
            return false;
        };
        units >= 0x10000
            && (1..=MAX_ENTITIES).contains(&count)
            && unit >= units
            && unit < units + count * ENTITY_SIZE
            && (unit - units) % ENTITY_SIZE == 0
    }
}

const GAME_LAYOUTS: [GameLayout; 2] = [GameLayout::at(0), GameLayout::at(0x2c0)];
const ENTITY_SIZE: usize = 0x7c0; // 0.8.1 (0.8.0: 0x788)
// Past any real match's; a count above it is the other kind's field.
const MAX_ENTITIES: usize = 0x4000;
// A player's champion: `Option<unit id>`.
const O_PLAYER_HAS_CHAMPION: usize = 0x9d8; // 0.8.0, 0.8.1 (0.8.0-beta: 0x918)
const O_PLAYER_CHAMPION: usize = 0x9e0; // 0.8.0, 0.8.1 (0.8.0-beta: 0x920)
// A shield record: `Option<owner>` at 0 / 8, then the amount.
const O_SHIELD_HAS_OWNER: usize = 0x0;
const O_SHIELD_OWNER: usize = 0x8;
const O_SHIELD_AMOUNT: usize = 0x28;

// A heal a carrier casts, on another unit or on itself, raised. Not the
// engine's regeneration ([`REGEN_FLAG`], [`REGEN_RETURN_RVAS`]), lifesteal or
// omnivamp ([`VAMP_RETURN_RVA`]), nor a heal of the mod's of that kind
// (`heal_shield_power::unraised`). `game` is the heal's own first argument, so
// the healer's total is the right match's.
unsafe extern "C" fn cap_heal(saved: *mut u64, _e: usize) -> u64 {
    if saved.is_null() {
        return 0;
    }
    let game = *saved.add(SAVED_RCX) as usize;
    let healer = *saved.add(SAVED_R9) as usize;
    let amount = saved.add(SAVED_ARG6);
    let returns_to = (*saved.add(SAVED_RETURN) as usize).wrapping_sub(super::exe_base_addr());
    if *amount == 0
        || *saved.add(SAVED_ARG7) as u8 == REGEN_FLAG
        || REGEN_RETURN_RVAS.contains(&returns_to)
        || returns_to == VAMP_RETURN_RVA
        || heal_shield_power::is_unraised()
    {
        return 0;
    }
    let percent = heal_shield_power::power(game, healer);
    if percent > 0.0 {
        *amount = heal_shield_power::raised(*amount as usize, percent) as u64;
    }
    0
}

// A shield a carrier casts, on another unit or on itself, raised.
unsafe extern "C" fn cap_shield(saved: *mut u64, _e: usize) -> u64 {
    if saved.is_null() {
        return 0;
    }
    let unit = *saved.add(SAVED_RCX) as usize;
    let record = *saved.add(SAVED_RDX) as usize;
    if let Some(game) = heal_shield_power::current_game() {
        raise_shield(game, unit, record);
    }
    0
}

unsafe fn raise_shield(game: usize, unit: usize, record: usize) -> Option<()> {
    // The unit must be one of this match's: the add-shield is handed no game,
    // so the match is the one this thread last ticked.
    // Finding it also tells which kind of game this is.
    let mut layouts = GAME_LAYOUTS.iter();
    let layout = layouts.find(|layout| unsafe { layout.holds(game, unit) })?;
    if read(record + O_SHIELD_HAS_OWNER)? != 1 {
        return None;
    }
    let caster = caster_champion(game, layout, read(record + O_SHIELD_OWNER)?)?;
    let percent = heal_shield_power::power(game, caster);
    if percent <= 0.0 {
        return None;
    }
    let amount = read(record + O_SHIELD_AMOUNT)?;
    *((record + O_SHIELD_AMOUNT) as *mut usize) = heal_shield_power::raised(amount, percent);
    Some(())
}

// The champion of the player a shield names as its owner.
unsafe fn caster_champion(game: usize, layout: &GameLayout, owner: usize) -> Option<usize> {
    let players = read(game + layout.players)?;
    let owners = read(game + layout.shield_owners)?;
    let count = read(game + layout.player_count)?.min(read(game + layout.shield_owner_count)?);
    if count > 64 {
        return None;
    }
    for index in 0..count {
        if read(owners + index * 8)? != owner {
            continue;
        }
        let player = read(players + index * 8)?;
        if read(player + O_PLAYER_HAS_CHAMPION)? == 0 {
            return None;
        }
        return read(player + O_PLAYER_CHAMPION);
    }
    None
}

unsafe fn read(addr: usize) -> Option<usize> {
    safe_read_u64(addr).map(|value| value as usize)
}

static HEAL_INSTALLED: AtomicU64 = AtomicU64::new(0);
static SHIELD_INSTALLED: AtomicU64 = AtomicU64::new(0);

// Installs both detours, from wherever the other hooks of this half install;
// each retries on its own after a failure ([`install_retry_due`]).
pub(super) fn install() {
    if !ENABLED {
        return;
    }
    static HEAL_RETRY: AtomicU64 = AtomicU64::new(0);
    static SHIELD_RETRY: AtomicU64 = AtomicU64::new(0);
    install_one(
        "heal",
        &HEAL_INSTALLED,
        &HEAL_RETRY,
        HEAL_RVA,
        HEAL_ORIG_LEN,
        &HEAL_PROLOGUE,
        cap_heal as *const () as usize,
    );
    install_one(
        "add-shield",
        &SHIELD_INSTALLED,
        &SHIELD_RETRY,
        SHIELD_RVA,
        SHIELD_ORIG_LEN,
        &SHIELD_PROLOGUE,
        cap_shield as *const () as usize,
    );
}

fn install_one(
    name: &str,
    installed: &AtomicU64,
    retry: &AtomicU64,
    rva: usize,
    orig_len: usize,
    prologue: &[u8],
    cap: usize,
) {
    let state = installed.load(Ordering::Relaxed);
    if state == 1 || (state == 2 && !install_retry_due(retry)) {
        return;
    }
    let r = unsafe { install_detour_generic(rva, orig_len, cap, prologue) };
    installed.store(if r.is_ok() { 1 } else { 2 }, Ordering::Relaxed);
    if state == 0 || r.is_ok() {
        crate::own_team_log::line(|| format!("heal/shield power: {name} hook @ {rva:#x}: {r:?}"));
    }
}
