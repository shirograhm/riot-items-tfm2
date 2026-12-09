//! The native half of the mod: what the stable mod API cannot express.
//!
//! - `own_team_only`: the buy and spawn detours hold the athlete pointer, so
//!   they can restrict the player's pins to the player's own athletes.
//! - The 5th and 6th item slots: the buy detour grows every build past the
//!   game's four, and four byte patches let the engine buy and draw them.
//! - Smart Builds rule 18: the route picker's detour takes the components
//!   `crate::route_choice` prefers in place of the game's random ones.
//!
//! Everything here is pinned to one exact game build (`check_game_version`):
//! hardcoded addresses, byte patches and struct offsets, re-derived every game
//! update.
#![allow(dead_code, unused_imports, unused_variables)]

use mod_api_stable::{RecordKindV1, StableClient};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::Mutex;

pub mod driver;
mod heal_shield;
mod vanilla_removal;

const TRACE_FILES: bool = false;

// ===========================================================================
//  WinAPI FFI
// ===========================================================================
type HMODULE = isize;
type DWORD = u32;
type BOOL = i32;
// Declared elsewhere in the crate with pointer types; on 64-bit Windows both
// pass the same way.
#[allow(clashing_extern_declarations)]
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HMODULE;
    fn GetModuleFileNameW(h: HMODULE, buf: *mut u16, n: DWORD) -> DWORD;
    fn VirtualQuery(addr: *const core::ffi::c_void, buf: *mut MemBasicInfo, len: usize) -> usize;
    fn VirtualProtect(addr: usize, size: usize, new_protect: u32, old_protect: *mut u32) -> BOOL;
    fn VirtualAlloc(addr: usize, size: usize, alloc_type: u32, protect: u32) -> usize;
    fn FlushInstructionCache(proc: usize, addr: usize, size: usize) -> BOOL;
    fn GetCurrentProcess() -> usize;
    fn AddVectoredExceptionHandler(first: u32, handler: VehHandler) -> usize;
}
#[repr(C)]
#[derive(Default)]
struct MemBasicInfo {
    base: usize,
    alloc_base: usize,
    alloc_protect: u32,
    _pad0: u32,
    region_size: usize,
    state: u32,
    protect: u32,
    mtype: u32,
    _pad1: u32,
}

// ===========================================================================
//  Memory-safety helpers (ported from scrim)
// ===========================================================================
unsafe fn readable(addr: usize, len: usize) -> bool {
    if addr < 0x10000 || len == 0 {
        return false;
    }
    let mut mbi = MemBasicInfo::default();
    let n = VirtualQuery(
        addr as *const _,
        &mut mbi,
        core::mem::size_of::<MemBasicInfo>(),
    );
    if n == 0 {
        return false;
    }
    const MEM_COMMIT: u32 = 0x1000;
    const READABLE: u32 = 0x02 | 0x04 | 0x20 | 0x40;
    const NOACCESS_GUARD: u32 = 0x01 | 0x100;
    if mbi.state != MEM_COMMIT {
        return false;
    }
    if mbi.protect & NOACCESS_GUARD != 0 {
        return false;
    }
    if mbi.protect & READABLE == 0 {
        return false;
    }
    addr + len <= mbi.base + mbi.region_size
}
unsafe fn writable(addr: usize, len: usize) -> bool {
    if addr < 0x10000 || len == 0 {
        return false;
    }
    let mut mbi = MemBasicInfo::default();
    let n = VirtualQuery(
        addr as *const _,
        &mut mbi,
        core::mem::size_of::<MemBasicInfo>(),
    );
    if n == 0 {
        return false;
    }
    const MEM_COMMIT: u32 = 0x1000;
    const WRITABLE: u32 = 0x04 | 0x08 | 0x40 | 0x80;
    const GUARD: u32 = 0x100;
    if mbi.state != MEM_COMMIT {
        return false;
    }
    if mbi.protect & GUARD != 0 {
        return false;
    }
    if mbi.protect & WRITABLE == 0 {
        return false;
    }
    addr + len <= mbi.base + mbi.region_size
}
// Whether `p` is on a committed executable page. A readable but non-executable
// page still faults under DEP, which the VEH cannot catch.
unsafe fn code_ptr_ok(p: usize) -> bool {
    if p < 0x10000 {
        return false;
    }
    let mut mbi = MemBasicInfo::default();
    if VirtualQuery(
        p as *const _,
        &mut mbi,
        core::mem::size_of::<MemBasicInfo>(),
    ) == 0
    {
        return false;
    }
    const MEM_COMMIT: u32 = 0x1000;
    const EXEC: u32 = 0x10 | 0x20 | 0x40 | 0x80; // PAGE_EXECUTE / _READ / _READWRITE / _WRITECOPY
    const BAD: u32 = 0x100 | 0x01; // GUARD | NOACCESS
    mbi.state == MEM_COMMIT && (mbi.protect & BAD) == 0 && (mbi.protect & EXEC) != 0
}

// ===========================================================================
//  SEH-safe reads - a VEH intercepts access violations (0xC0000005) and returns failure instead of crashing.
//  SEH[]: 0=active 1=tid 2=land_rip 3=land_rsp 4=land_rbp 5=code_lo 6=code_hi 7=faults
// ===========================================================================
#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    rec: usize,
    addr: usize,
    nparams: u32,
    _p: u32,
    params: [usize; 15],
}
#[repr(C)]
struct ExceptionPointers {
    rec: *mut ExceptionRecord,
    ctx: *mut core::ffi::c_void,
}
type VehHandler = extern "system" fn(*mut ExceptionPointers) -> i32;

// Per-thread SEH state, so guarded reads on the sim workers never contend: the
// VEH runs on the faulting thread and reads its own copy. `Cell`, `const` init
// and no `Drop` keep the handler free of allocation, locks and panics; slot 1
// is unused.
#[repr(C)]
struct SehTls {
    v: [core::cell::Cell<u64>; 8],
}
thread_local! {
    static SEH_T: SehTls = const { SehTls { v: [const { core::cell::Cell::new(0) }; 8] } };
}
#[inline(always)]
fn seh_ptr() -> *mut u64 {
    // Cell<u64> is repr(transparent) -> [Cell<u64>;8] and [u64;8] have identical layout.
    SEH_T.with(|s| s.v.as_ptr() as *mut u64)
}
static SEH_INSTALLED: AtomicBool = AtomicBool::new(false);

extern "system" fn seh_veh(p: *mut ExceptionPointers) -> i32 {
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    unsafe {
        if p.is_null() {
            return CONTINUE_SEARCH;
        }
        let rec = (*p).rec;
        if rec.is_null() {
            return CONTINUE_SEARCH;
        }
        if (*rec).code != 0xC0000005 {
            return CONTINUE_SEARCH;
        }
        // `try_with`: pass the fault on if this thread's TLS is being torn
        // down, since the handler must not panic.
        let Ok(g) = SEH_T.try_with(|s| s.v.as_ptr() as *mut u64) else {
            return CONTINUE_SEARCH;
        };
        if *g.add(0) == 0 {
            return CONTINUE_SEARCH;
        }
        let ctx = (*p).ctx as usize;
        if ctx == 0 {
            return CONTINUE_SEARCH;
        }
        let rip = *((ctx + 0xF8) as *const u64);
        if rip < *g.add(5) || rip >= *g.add(6) {
            return CONTINUE_SEARCH;
        }
        *((ctx + 0xF8) as *mut u64) = *g.add(2); // Rip = land_rip
        *((ctx + 0x98) as *mut u64) = *g.add(3); // Rsp = land_rsp
        *((ctx + 0xA0) as *mut u64) = *g.add(4); // Rbp = land_rbp
        *g.add(7) += 1; // fault counter
        CONTINUE_EXECUTION
    }
}
fn seh_install() {
    if SEH_INSTALLED.swap(true, Ordering::Relaxed) {
        return;
    }
    unsafe {
        AddVectoredExceptionHandler(1, seh_veh);
    }
}
#[inline(never)]
unsafe fn safe_copy(dst: *mut u8, src: *const u8, len: usize) -> bool {
    if !SEH_INSTALLED.load(Ordering::Relaxed) {
        return false;
    }
    let g = seh_ptr();
    let mut ok: u64;
    core::arch::asm!(
        "lea rax, [rip + 200f]",
        "mov [{g} + 40], rax",
        "lea rax, [rip + 201f]",
        "mov [{g} + 48], rax",
        "lea rax, [rip + 202f]",
        "mov [{g} + 16], rax",
        "mov [{g} + 24], rsp",
        "mov [{g} + 32], rbp",
        "mov qword ptr [{g} + 0], 1",
        "cld",
        "200:",
        "rep movsb",
        "201:",
        "mov {ok}, 1",
        "jmp 203f",
        "202:",
        "mov {ok}, 0",
        "203:",
        "mov qword ptr [{g} + 0], 0",
        g = in(reg) g,
        ok = out(reg) ok,
        inout("rcx") len => _,
        inout("rdi") dst => _,
        inout("rsi") src => _,
        out("rax") _,
    );
    ok != 0
}
unsafe fn safe_read_u64(addr: usize) -> Option<u64> {
    let mut b = [0u8; 8];
    if safe_copy(b.as_mut_ptr(), addr as *const u8, 8) {
        Some(u64::from_le_bytes(b))
    } else {
        None
    }
}
unsafe fn safe_read_bytes(addr: usize, len: usize, out: &mut Vec<u8>) -> bool {
    if len == 0 || len > 4096 {
        return false;
    }
    out.clear();
    out.resize(len, 0);
    safe_copy(out.as_mut_ptr(), addr as *const u8, len)
}

// ===========================================================================
//  Logging / paths
// ===========================================================================
fn exe_path() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let n = unsafe {
        GetModuleFileNameW(
            GetModuleHandleW(core::ptr::null()),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    };
    if n == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n as usize])))
}
// Where this half's diagnostic files live: beside the host DLL, which may be a
// Workshop folder outside the game directory.
fn mod_dir() -> Option<PathBuf> {
    crate::config::dll_dir()
}

// ===========================================================================
//  Mod item registry (filled once, from the catalog the item-build detour is handed)
// ===========================================================================
static MOD_REGISTRY: Mutex<Vec<String>> = Mutex::new(Vec::new()); // idx i -> key (game ID = 30+i)
static MOD_FINALS: Mutex<Vec<u64>> = Mutex::new(Vec::new()); // mod item IDs whose next_tier is empty
static MODITEMS_DONE: AtomicBool = AtomicBool::new(false);

// The game's 30 item keys in id order (0..29); ids from 30 on are
// `MOD_REGISTRY`'s.
const VANILLA_KEYS: [&str; 30] = [
    "iron_blade",
    "soldiers_longsword",
    "ruinous_blade",
    "conquerors_greatsword",
    "warlords_final_judgement",
    "dagger",
    "wind_dagger",
    "twin_stormblade",
    "thunderclaw",
    "storm_sovereign",
    "steel_armor",
    "gatekeepers_armor",
    "black_knights_heavy_plate",
    "eternal_iron_plate",
    "impregnable_fortress",
    "mystic_cloak",
    "night_hood",
    "dusk_raven",
    "souls_edge",
    "veil_of_annihilation",
    "arcane_crystal",
    "spirit_crystal",
    "staff_of_rapture",
    "angels_fang",
    "prophet_of_the_abyss",
    "vital_orb",
    "hardened_heart",
    "ring_of_reincarnation",
    "hourglass_of_eternity",
    "giants_horn_shard",
];

// Whether the mod-item registry is built, so the hook can skip assembling the
// catalog argument (two allocations per item, for every team of every match).
pub(crate) fn item_catalog_recorded() -> bool {
    MODITEMS_DONE.load(Ordering::Relaxed)
}

// Fills `MOD_REGISTRY`/`MOD_FINALS` from the catalog the item-build detour is
// handed, `(key, next_tier)` per entry. Ids are `0..30` vanilla and `30 + i`
// for `MOD_REGISTRY[i]`, used only inside this module (injection resolves keys
// by name), so catalog order is fine.
fn record_item_catalog(catalog: Vec<(String, Vec<String>)>) {
    if catalog.is_empty() || MODITEMS_DONE.swap(true, Ordering::Relaxed) {
        return;
    }

    // Pass 1: every key something upgrades into, vanilla included, since a mod
    // item can be a vanilla component's upgrade.
    let built_into: std::collections::HashSet<&str> = catalog
        .iter()
        .flat_map(|(_, next)| next.iter().map(String::as_str))
        .collect();

    let is_vanilla = |k: &str| k == "ironsword" || VANILLA_KEYS.contains(&k);

    let mut registry: Vec<String> = Vec::new();
    let mut finals: Vec<u64> = Vec::new();
    for (key, next_tier) in catalog.iter() {
        if is_vanilla(key) {
            continue;
        }
        let id = 30 + registry.len() as u64;
        // Pass 2: a final has no next tier and something builds into it, which
        // rules out lone components. Upgraded boots pass too, but Smart Builds
        // places those.
        if next_tier.is_empty()
            && built_into.contains(key.as_str())
            && !crate::smart_builds::is_boots(key)
        {
            finals.push(id);
        }
        registry.push(key.clone());
    }

    *MOD_REGISTRY.lock().unwrap_or_else(|e| e.into_inner()) = registry;
    *MOD_FINALS.lock().unwrap_or_else(|e| e.into_inner()) = finals;
    // `auto_cands` memoizes on first call, so drop any list built before the
    // registry.
    *AUTO_CANDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// The registry as recorded, `MOD_REGISTRY`'s keys and `MOD_FINALS`, for
// `crate::multiplayer` to send a guest; `None` until recorded.
pub(crate) fn item_registry() -> Option<(Vec<String>, Vec<u64>)> {
    if !MODITEMS_DONE.load(Ordering::Relaxed) {
        return None;
    }
    let registry = MOD_REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let finals = MOD_FINALS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    (!registry.is_empty()).then_some((registry, finals))
}

// The host's registry, where this game has recorded none: a guest runs no
// item-build detour to record one from, and the automatic 5th and 6th items
// are drawn from this list ([`auto_cands`]), so it has to be the host's.
pub(crate) fn adopt_item_registry(registry: Vec<String>, finals: Vec<u64>) {
    if registry.is_empty() || MODITEMS_DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    *MOD_REGISTRY.lock().unwrap_or_else(|e| e.into_inner()) = registry;
    *MOD_FINALS.lock().unwrap_or_else(|e| e.into_inner()) = finals;
    *AUTO_CANDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// Every mod final item as (game id, key).
fn mod_final_opts_all() -> Vec<(u64, String)> {
    let finals = MOD_FINALS.lock().unwrap_or_else(|e| e.into_inner());
    let reg = MOD_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    finals
        .iter()
        .filter_map(|&id| {
            let i = (id as usize).checked_sub(30)?;
            reg.get(i).map(|k| (id, k.clone()))
        })
        .collect()
}

// Vanilla category (1-6) -> its final's game id, as the game's c6 jump table
// maps them (cat1 = AD .. cat6 = HP).
const VANILLA_FINAL: [u64; 6] = [4, 24, 9, 14, 19, 29];

// ===========================================================================
//  Live match build injection
// ===========================================================================

const TRAMPOLINE_DEBUG_PASSTHROUGH: bool = false; // diagnostic: the stub only runs the original instructions

static PLAYER_TEAM_ID: AtomicU64 = AtomicU64::new(u64::MAX); // u64::MAX = not captured
const O_ATHLETE_ID: usize = 0x930; // 0.8.0 (0.8.0-beta: 0x870, 0.7.0-beta2..0.7.4: 0x810, 0.6.3: 0x7f0)

// The athlete fields this module reads, named so a layout migration finds every
// reader. Re-derived each update off the spawn function (`SPAWN_RVA`) and the
// buy resolver; the struct moves by different amounts in different places, so
// never shift every field by one delta.
//
// A candidate reader whose offsets did not move between builds is walking
// another struct. Since 0.6.3 the roster is a `Vec` of pointers to athletes, so
// there is no stride. 0.7.0-beta2 grew the athlete by 0x20 below the champion
// String, as mainline 0.6.5 did, so every field here moved by exactly that
// (pairdiff of spawn, buy_item, the resolver and the roster walk, plus both
// spawn callers' copy size). 0.8.0-beta grew it by 0x60 between the build `Vec`
// and the id: the id, team, gold, position and copy size moved by that, the
// champion String, the items and the build did not (pairdiff of spawn, the
// resolver, both spawn callers and the roster walk). 0.8.0 grew it by another
// 0xc0 in the same place (the same fields, the same pairdiffs).
const O_ATHLETE_CHAMP_PTR: usize = 0x300; // 0.7.0-beta2 (0.7.0-beta, 0.6.3: 0x2e0)
const O_ATHLETE_CHAMP_LEN: usize = 0x308; // 0.7.0-beta2 (0.7.0-beta, 0.6.3: 0x2e8)
const O_ATHLETE_TEAM: usize = 0x940; // 0.8.0 (0.8.0-beta: 0x880, 0.7.0-beta2..0.7.4: 0x820, 0.6.3: 0x800)
const O_ATHLETE_POS: usize = 0x9d0; // dword. 0.8.0 (0.8.0-beta: 0x910, 0.7.0-beta2..0.7.4: 0x8b0, 0.6.3: 0x890)
// The owned-item count, the build `Vec` (`{cap, ptr, len}`), the size of the
// athlete the spawn callers copy, and the `Game` fields the spawn detour reads.
const O_ATHLETE_ITEMS_LEN: usize = 0x338; // 0.7.0-beta2 (0.7.0-beta, 0.6.3: 0x318)
// The items `Vec`'s pointer, the word before its length. Elements are 16 bytes,
// an item and its vtable, like a catalog entry.
const O_ATHLETE_ITEMS_PTR: usize = O_ATHLETE_ITEMS_LEN - 8;
const O_ATHLETE_BUILD_CAP: usize = 0x370; // 0.7.0-beta2 (0.7.0-beta, 0.6.3: 0x350)
const O_ATHLETE_BUILD_PTR: usize = 0x378; // 0.7.0-beta2 (0.7.0-beta, 0.6.3: 0x358)
const O_ATHLETE_BUILD_LEN: usize = 0x380; // 0.7.0-beta2 (0.7.0-beta, 0.6.3: 0x360)
const ATHLETE_COPY_SIZE: usize = 0x9d8; // 0.8.0 (0.8.0-beta: 0x918, 0.7.0-beta2..0.7.4: 0x8b8, 0.6.3: 0x898)
const O_GAME_PROVIDER: usize = 0x1b40; // 0.7.1..0.8.0 (0.6.3..0.7.0: 0x1ba0, 0.6.2: 0x1dc0)
// The catalog `Vec` (`{cap, ptr, len}`, 16-byte entries) the buy context's +0x30
// points at. The tick driver builds that context on its stack and stores `lea
// rcx,[Game+0x1d38]` at +0x30 (0.8.0: 0x15af8d0 +0xc67; 0.8.0-beta: 0x1feba80 +0xc67; 0.7.4: 0x199bb30 +0x113b; 0.7.3: 0x16349a0; 0.7.2: 0x145aa60; 0.7.1: 0x1474070), and
// the catalog builder takes the same `lea rdx,[rdi+0x1d38]` at +0x287. To
// re-derive, follow the `[Game+0x1b58]` vtable's +0x20 call (run_tick) back to
// its `lea r9,[rbp+ctx]` and read what lands at ctx+0x30.
//
// 0.7.1 had pinned 0x1e90/0x1e98 instead, the hash table at +0x1e88 of the
// object `[Game+0x1b50]` returns (spawn's `lea rcx,[r14+..]`), so these read its
// bucket mask and growth-left and spawn's catalog scan was skipped.
const O_GAME_CATALOG_PTR: usize = 0x1d40; // 0.7.1..0.8.0 (0.7.1 shipped 0x1e90 by mistake; 0.6.3..0.7.0: 0x1da0, 0.6.2: 0x1fd0)
const O_GAME_CATALOG_LEN: usize = 0x1d48; // 0.7.1..0.8.0 (0.7.1 shipped 0x1e98 by mistake; 0.6.3..0.7.0: 0x1da8, 0.6.2: 0x1fd8)
static MY_ATHLETES: AtomicPtr<std::collections::HashSet<u64>> =
    AtomicPtr::new(core::ptr::null_mut());
static MY_ATH_PREV: AtomicPtr<std::collections::HashSet<u64>> =
    AtomicPtr::new(core::ptr::null_mut());
static MY_ATH_N: AtomicU64 = AtomicU64::new(0); // published starter count (0 = not obtained)
static ROSTER_TICK: AtomicU64 = AtomicU64::new(0);
// Publishes my team's starting roster. The previous set is freed one swap
// later, since a sim thread may still be reading it.
fn publish_my_athletes(set: std::collections::HashSet<u64>) {
    MY_ATH_N.store(set.len() as u64, Ordering::Relaxed);
    let boxed = Box::into_raw(Box::new(set));
    let old = MY_ATHLETES.swap(boxed, Ordering::AcqRel);
    let stale = MY_ATH_PREV.swap(old, Ordering::AcqRel);
    if !stale.is_null() {
        unsafe {
            drop(Box::from_raw(stale));
        }
    }
}
// The lane `athlete` plays this match, from `O_ATHLETE_POS` (the game's
// `Position`, Top = 0); `None` when it is not one of the five.
unsafe fn athlete_lane(athlete: usize) -> Option<crate::build_config::Role> {
    let pos = (safe_read_u64(athlete + O_ATHLETE_POS)? & 0xffff_ffff) as usize;
    (pos < 5).then(|| crate::build_config::Role::from_lane_code(pos))
}
// Whether this athlete is on my team (contracted, or in the last starting
// five); `None` while the roster is unknown, before the management screen is
// visited.
#[inline]
unsafe fn is_my_athlete(athlete: usize) -> Option<bool> {
    let p = MY_ATHLETES.load(Ordering::Acquire);
    if p.is_null() || (*p).is_empty() {
        return None;
    }
    let aid = safe_read_u64(athlete + O_ATHLETE_ID)?;
    // Athlete id 0 is a real player in some saves, so it must not be filtered
    // out here.
    Some((*p).contains(&aid))
}
// The player whose builds `athlete` takes: this one ([`is_my_athlete`]), or in
// multiplayer another, by the team they sent it under
// (`crate::multiplayer::owner_of`). Where both claim it, the lower team id,
// which every machine agrees on. `None` for an athlete no player manages, and
// while the roster is unknown.
unsafe fn pin_owner(athlete: usize) -> Option<crate::build_config::PinOwner> {
    use crate::build_config::PinOwner;
    let mine = is_my_athlete(athlete) == Some(true);
    if !crate::multiplayer::active() {
        return mine.then_some(PinOwner::Own);
    }
    match crate::multiplayer::owner_of(safe_read_u64(athlete + O_ATHLETE_ID)?) {
        Some(team) if !mine || team < PLAYER_TEAM_ID.load(Ordering::Relaxed) => {
            Some(PinOwner::Player(team))
        }
        _ => mine.then_some(PinOwner::Own),
    }
}
// [`pin_owner`], with the guard that has this thread's pin lookups read that
// player's builds until it drops. Taken before any pin is looked up.
unsafe fn take_pin_owner(
    athlete: usize,
) -> (
    Option<crate::build_config::PinOwner>,
    crate::build_config::PinOwnerScope,
) {
    let owner = pin_owner(athlete);
    (
        owner,
        crate::build_config::pin_owner_scope(owner.unwrap_or_default()),
    )
}
// The player's team id, once its athletes are published: what
// `crate::multiplayer` sends the player's builds under.
pub(crate) fn my_team_id() -> Option<u64> {
    let team = PLAYER_TEAM_ID.load(Ordering::Relaxed);
    (team < 10000 && MY_ATH_N.load(Ordering::Relaxed) > 0).then_some(team)
}
// The athletes the player's builds go to ([`is_my_athlete`]), sorted. Only from
// the client thread, which publishes them, so the set is never freed under it.
pub(crate) fn my_athletes() -> Vec<u64> {
    let p = MY_ATHLETES.load(Ordering::Acquire);
    if p.is_null() {
        return Vec::new();
    }
    let mut ids: Vec<u64> = unsafe { (*p).iter().copied().collect() };
    ids.sort_unstable();
    ids
}
// `__rust_realloc` (rcx = ptr, rdx = old, r8 = align, r9 = new) -> rax. When no
// signature pairs, find it by its body: `mov rdi,r9 / mov rsi,rcx / cmp
// r8,0x11` is unique in .text and tail-jumps to HeapReAlloc.
const RVA_REALLOC: usize = 0x3d2a4a0; // 0.8.0 (0.8.0-beta: 0x3b97510, 0.7.4: 0x3656bc0); exe2exe strict unique, 174 bytes
type ReallocFn = unsafe extern "win64" fn(usize, usize, usize, usize) -> usize;
// The first 12 bytes of `RVA_REALLOC`, checked before every call, so a stale
// address declines (the build keeps the game's four) instead of crashing as it
// did on 2026-09-16.
const REALLOC_PROLOGUE: [u8; 12] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28,
];

// Whether `RVA_REALLOC` still starts with [`REALLOC_PROLOGUE`]. Read once and
// cached: the image does not change under a running game.
fn realloc_ok() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 ok, 2 mismatch
    match STATE.load(Ordering::Relaxed) {
        1 => return true,
        2 => return false,
        _ => {}
    }
    let addr = exe_base_addr() + RVA_REALLOC;
    let mut bytes = Vec::new();
    let ok = unsafe { safe_read_bytes(addr, REALLOC_PROLOGUE.len(), &mut bytes) }
        && bytes[..] == REALLOC_PROLOGUE[..];
    STATE.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
    ok
}
static EXE_BASE_CACHE: AtomicUsize = AtomicUsize::new(0);
fn exe_base_addr() -> usize {
    let b = EXE_BASE_CACHE.load(Ordering::Relaxed);
    if b != 0 {
        return b;
    }
    let v = unsafe { GetModuleHandleW(core::ptr::null()) as usize };
    EXE_BASE_CACHE.store(v, Ordering::Relaxed);
    v
}

// Catalog index -> item name, through the entry's name getter (vtable +0x58).
// Reads are VEH-guarded rather than `readable` (a `VirtualQuery` syscall each),
// and the getter is proven code once ([`name_getter_ok`]).
unsafe fn catalog_name_at(ctx: usize, idx: u64) -> Option<String> {
    if ctx < 0x10000 {
        return None;
    }
    let coll = safe_read_u64(ctx + 0x30)? as usize;
    if coll < 0x10000 {
        return None;
    }
    catalog_name_in(
        safe_read_u64(coll + 8)? as usize,
        safe_read_u64(coll + 0x10)?,
        idx,
    )
}

// [`catalog_name_at`] on an already-read catalog array (`data`/`len`), so the
// index cache can re-check an index without a context.
unsafe fn catalog_name_in(data: usize, len: u64, idx: u64) -> Option<String> {
    if idx >= len || data < 0x10000 {
        return None;
    }
    let e = data + (idx as usize) * 16;
    let edata = safe_read_u64(e)? as usize;
    let evt = safe_read_u64(e + 8)? as usize;
    if edata < 0x10000 || evt < 0x10000 {
        return None;
    }
    let namefn = safe_read_u64(evt + 0x58)? as usize;
    if !name_getter_ok(namefn) {
        return None;
    }
    let f: unsafe extern "win64" fn(usize) -> usize = core::mem::transmute(namefn);
    let nobj = f(edata);
    if nobj < 0x10000 {
        return None;
    }
    let chars = safe_read_u64(nobj + 8)? as usize;
    let nlen = safe_read_u64(nobj + 0x10)? as usize;
    if chars < 0x10000 || nlen == 0 || nlen > 64 {
        return None;
    }
    let mut name = Vec::new();
    if !safe_read_bytes(chars, nlen, &mut name) {
        return None;
    }
    Some(String::from_utf8_lossy(&name).into_owned())
}

// Match-start launcher hook: captures the rendered match's seed (r8) as
// `LIVE_SEED`, which gates the buy hook. Re-derived each update as the
// seedctor's caller: it calls the seedctor more than once (three times up to
// 0.7.0-beta, twice since 0.7.0-beta2) with rdx = the seed it saved at entry
// (`mov r12,r8`, `mov rdi,r8` since 0.7.0-beta2), and its chkstk frame size is a
// fingerprint (`tools/rederive.py frames`).
const CL_LAUNCHER_RVA: usize = 0x15b71b0; // 0.8.0 (0.8.0-beta: 0x1ff3220, 0.7.4: 0x19a3370); the seedctor's two-site caller (+0x1ad/+0x282), 3411 bytes (0.8.0-beta: 3408, +0x1aa/+0x27f)
const CL_LAUNCHER_PROLOGUE: [u8; 17] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0xb8, 0x58, 0xc8, 0x01,
    0x00,
]; // 0.8.0: 8 push + mov eax,0x1c858, the frame size, which moves most updates (0.8.0-beta: 0x1c838, 0.7.2..0.7.4: 0x1c728, 0.7.0-beta2..0.7.1: 0x16ee8)
static CLAUNCH_INSTALLED: AtomicU64 = AtomicU64::new(0);
// Whether the current match is a comp test, where the user builds both sides:
// there is no "my team", so the team gate is bypassed.
static COMPTEST_MATCH: AtomicBool = AtomicBool::new(false);
static CLAUNCH_STUB: AtomicU64 = AtomicU64::new(0); // address of our launcher stub (for re-validating the entry point)
static LAUNCH_WAIT: AtomicU64 = AtomicU64::new(0); // frames spent waiting for serpen to install
unsafe extern "C" fn cap_launcher(saved: *mut u64, _e: usize) -> u64 {
    // Minimal detour: the launcher has a 91KB chkstk frame and fires for every
    // background match, so this body does raw reads and atomics only (no
    // format!, fs, locks or TLS lazy-init).
    if saved.is_null() {
        return 0;
    }
    let seed = *saved.add(2); // r8 = arg3 = seed
    let retaddr = *saved.add(10); // call-site retaddr (above the stub's 10 pushes)
    let base = GetModuleHandleW(core::ptr::null()) as u64;
    if base == 0 || retaddr < base {
        return 0;
    }
    let rva = retaddr - base;
    // The caller's return address says which match this is: spectate, my match,
    // a comp test or its record replay are on screen. Every other caller is a
    // background sim and must never be added; these are 0.5.3's addresses and
    // were never re-derived (see `build_config::training_match`).
    let is_comptest = rva == 0x1925f12 || rva == 0x18f718e;
    if (rva == 0x9a3287 || rva == 0x9a7b03 || is_comptest) && seed != 0 {
        let prev = LIVE_SEED.swap(seed, Ordering::Relaxed);
        if prev != seed {
            RENDER_PROVIDER.store(0, Ordering::Relaxed);
        } // new match seed -> the ctor right after re-captures the provider
        COMPTEST_MATCH.store(is_comptest, Ordering::Relaxed);
    }
    0
}
static HK_L_TICK: AtomicU64 = AtomicU64::new(0);
fn install_launcher_hook() {
    // Runs every frame, so it uses the cached exe base and VEH-guarded reads,
    // and once tried re-checks only every 60 frames (~1 s).
    if CLAUNCH_INSTALLED.load(Ordering::Relaxed) != 0 {
        if HK_L_TICK.fetch_add(1, Ordering::Relaxed) % 60 != 0 {
            return;
        }
    }
    // Coexists with serpen: when its hook (a movabs entry) is present we chain
    // behind it, so we wait up to 240 frames for it before installing alone.
    // The later re-checks re-chain if anyone overwrites ours.
    let base = exe_base_addr();
    if base == 0 {
        return;
    }
    let fn_addr = base + CL_LAUNCHER_RVA;
    let Some(w0) = (unsafe { safe_read_u64(fn_addr) }) else {
        return;
    };
    let b0 = (w0 & 0xff) as u8;
    let b1 = ((w0 >> 8) & 0xff) as u8;
    let cur_tgt: usize = if b0 == 0x48 && b1 == 0xb8 {
        match unsafe { safe_read_u64(fn_addr + 2) } {
            Some(t) => t as usize,
            None => return,
        } // movabs imm64 = fn+2..+10
    } else {
        0
    };
    let our = CLAUNCH_STUB.load(Ordering::Relaxed) as usize;
    if our != 0 && cur_tgt == our {
        CLAUNCH_INSTALLED.store(1, Ordering::Relaxed);
        return;
    } // entry point = our stub -> fine
    let is_foreign = b0 == 0x48 && cur_tgt >= 0x10000 && cur_tgt != our; // a foreign hook (serpen etc.) is present
    let waited = LAUNCH_WAIT.fetch_add(1, Ordering::Relaxed);
    if !is_foreign && b0 != 0x48 && waited < 240 {
        return;
    }
    // Install, or re-chain behind a foreign hook (`install_detour_generic`
    // detects it).
    let r = unsafe {
        install_detour_generic(
            CL_LAUNCHER_RVA,
            12,
            cap_launcher as *const () as usize,
            &CL_LAUNCHER_PROLOGUE,
        )
    };
    match r {
        Ok(stub) => {
            CLAUNCH_STUB.store(stub as u64, Ordering::Relaxed);
            CLAUNCH_INSTALLED.store(1, Ordering::Relaxed);
        }
        Err(_) => CLAUNCH_INSTALLED.store(2, Ordering::Relaxed),
    }
}

// Seed-ctor hook: the provider constructed with `LIVE_SEED` (rcx = provider,
// rdx = seed) is the rendered sim, recorded as `RENDER_PROVIDER`. The seed
// field itself is the RNG's running state, so providers are compared by address
// instead.
const SEEDCTOR_RVA: usize = 0x1ba93a0; // 0.8.0 (0.8.0-beta: 0x1b3ab90, 0.7.4: 0x19b2bf0); exe2exe strict at 160 bytes, 2361 bytes (0.8.0-beta: 2343); holds the seed store after `mov qword [rsi+0x70],-1 / mov qword [rsi],0 / mov qword [rsi+0x10],0` (a unique run), and the launcher calls it twice
const O_PROVIDER_SEED: usize = 0x143e0; // 0.8.0 (0.8.0-beta: 0x143c8, 0.7.2..0.7.4: 0x142f8, 0.6.3..0.7.1: 0xec88): `mov [rsi+0x143e0],rax` at seedctor +0x726
const SEEDCTOR_PROLOGUE: [u8; 12] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53,
]; // 8 push; the chkstk call after them stays in place
const SEEDCTOR_ORIG_LEN: usize = 12; // the 8 pushes only; the jmp back lands on `mov eax,frame`
static SEEDCTOR_INSTALLED: AtomicU64 = AtomicU64::new(0);
static RENDER_PROVIDER: AtomicU64 = AtomicU64::new(0); // the rendered sim's provider (the primary is_live gate)
static LIVE_SEED: AtomicU64 = AtomicU64::new(0); // the rendered match's seed, from the launcher hook
unsafe extern "C" fn cap_seed_ctor(saved: *mut u64, _e: usize) -> u64 {
    if saved.is_null() {
        return 0;
    }
    let provider = *saved; // saved+0 = rcx = arg1 = provider(this)
    let seed = *saved.add(1); // saved+1 = rdx = arg2 = seed(=launcher r8)
    let ls = LIVE_SEED.load(Ordering::Relaxed);
    if ls != 0 && seed == ls && provider >= 0x10000 && provider < 0x0000_8000_0000_0000 {
        RENDER_PROVIDER.store(provider as u64, Ordering::Relaxed);
    }
    0
}
fn install_seed_ctor_hook() {
    let state = SEEDCTOR_INSTALLED.load(Ordering::Relaxed);
    if state == 1 {
        return;
    }
    // A failed attempt backs off ([`install_retry_due`]); the untried first
    // frame is not delayed.
    static RETRY: AtomicU64 = AtomicU64::new(0);
    if state == 2 && !install_retry_due(&RETRY) {
        return;
    }
    let r = unsafe {
        install_detour_generic(
            SEEDCTOR_RVA,
            SEEDCTOR_ORIG_LEN,
            cap_seed_ctor as *const () as usize,
            &SEEDCTOR_PROLOGUE,
        )
    };
    SEEDCTOR_INSTALLED.store(if r.is_ok() { 1 } else { 2 }, Ordering::Relaxed);
}

// Spawn hook: every build-creation path goes through this one function (rcx =
// Game, rdx = a stack copy of the athlete, copied into the provider
// afterwards), so build targets written here are bought up to like any other
// build.
//
// To re-derive it, look for the athlete gold store `mov [rdx+<gold>],rax` at
// +0x41 (8-push prologue, two direct callers that memcpy `ATHLETE_COPY_SIZE`
// bytes into rdx), or for its Game-field reads (0x1ba0..0x1bb8 in 0.6.3).
const SPAWN_RVA: usize = 0x15ba450; // 0.8.0 (0.8.0-beta: 0x1ff64b0, 0.7.4: 0x19a6540); exe2exe strict at 64 bytes, 1786 bytes both; callers 0x15b9bd0 (579 bytes) and 0x15af7c0 (199)
const SPAWN_PROLOGUE: [u8; 12] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53,
]; // 8 push (12B), then `sub rsp`
const SPAWN_ORIG_LEN: usize = 12; // the 8 pushes, an instruction boundary
const SPAWN_INJECT_ENABLED: bool = true; // the only path that can set slot 0 under `own_team_only`
static SPAWN_INSTALLED: AtomicU64 = AtomicU64::new(0);
unsafe extern "C" fn cap_spawn(saved: *mut u64, _e: usize) -> u64 {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _probe = crate::perf::Probe::sim(crate::perf::Section::SpawnDetour);
        if !SPAWN_INJECT_ENABLED || saved.is_null() {
            return;
        }
        let game = *saved as usize; // rcx = Game
        let athlete = *saved.add(1) as usize; // rdx = athlete (stack copy, the final build)
        if game < 0x10000 || athlete < 0x10000 {
            return;
        }
        // Smart Builds rule 18's lineups, under either team setting: every
        // athlete of a match spawns here before it plays.
        spawn_note_lineup(game, athlete);
        // The rest only under `own_team_only`: otherwise
        // `item_build_hook::decide_build` has already set these slots on the
        // stable API, and two writers would fight over them.
        if !crate::build_config::own_team_only_enabled() {
            return;
        }
        // (1) The match's provider, watched or not: under `own_team_only` this
        // only writes to the player's own five.
        let provider = match safe_read_u64(game + O_GAME_PROVIDER) {
            Some(p) => p,
            None => return,
        };
        if provider < 0x10000 || provider >= 0x0000_8000_0000_0000 {
            return;
        }
        // (2) The champion.
        if !readable(athlete, ATHLETE_COPY_SIZE) {
            return;
        }
        let cptr = rd_u64(athlete + O_ATHLETE_CHAMP_PTR) as usize;
        let clen = rd_u64(athlete + O_ATHLETE_CHAMP_LEN) as usize;
        if cptr < 0x10000 || clen == 0 || clen > 48 || !readable(cptr, clen) {
            return;
        }
        let champ_cow =
            String::from_utf8_lossy(std::slice::from_raw_parts(cptr as *const u8, clen));
        let champ: &str = champ_cow.as_ref();
        // Every athlete, pins or not, while a lane or 5v5 test is on: this is
        // how the buy detour tells the test's match from the league fixtures
        // simulating alongside it.
        crate::build_config::note_test_spawn(
            safe_read_u64(provider as usize + O_PROVIDER_SEED).unwrap_or(0),
            champ,
        );
        // Before any pin is looked up: the lane every lookup below resolves in,
        // and (3) whose builds they read, by athlete id in my roster (in
        // multiplayer, or another player's): the sim has no team id, so
        // membership is the only test.
        crate::build_config::set_athlete_lane(athlete_lane(athlete));
        let (owner, _owner_scope) = take_pin_owner(athlete);
        if !crate::build_config::has_pins(champ) {
            return;
        }
        crate::own_team_log::line(|| {
            format!(
                "spawn: {} aid={:?} provider=0x{:x} seed=0x{:x} lane={:?} mine={:?} owner={:?} roster_n={}",
                champ,
                safe_read_u64(athlete + O_ATHLETE_ID),
                provider,
                safe_read_u64(provider as usize + O_PROVIDER_SEED).unwrap_or(0),
                athlete_lane(athlete),
                is_my_athlete(athlete),
                owner,
                MY_ATH_N.load(Ordering::Relaxed)
            )
        });
        // An athlete no player manages, or one not known to be a player's, is
        // left alone, since putting the player's build on the enemy is worse
        // than missing slot 0. The roster comes from every athlete's contract
        // (`roster_scan_step`), so it is known from load.
        if owner.is_none() {
            return;
        }
        // (4) Write the build targets. The catalog is the `Vec` at
        // `O_GAME_CATALOG_PTR`/`_LEN` (16-byte entries), the same index space
        // the buy context uses.
        let cat_base = rd_u64(game + O_GAME_CATALOG_PTR) as usize;
        let cat_len = rd_u64(game + O_GAME_CATALOG_LEN);
        let bptr = rd_u64(athlete + O_ATHLETE_BUILD_PTR) as usize;
        let blen = rd_u64(athlete + O_ATHLETE_BUILD_LEN);
        if bptr < 0x10000 || blen == 0 || blen > 8 || !writable(bptr, (blen as usize) * 8) {
            return;
        }
        if cat_base < 0x10000 || cat_len == 0 || cat_len > 100000 {
            // vanilla designations need no scan, so keep going
        } else {
            let held = spawn_build_names(bptr, blen, cat_base, cat_len);
            // The stable hook gave this athlete the pin-free build both teams
            // get; swap in the pin-aware one it recorded before the pins are
            // written. Not in multiplayer: only the host's server records
            // those, and every machine has to plant the same pins.
            if !crate::multiplayer::active() {
                spawn_paste_pinned_build(champ, bptr, blen, cat_base, cat_len);
            }
            crate::own_team_log::line(|| {
                format!(
                    "spawn: {} held={:?} after_swap={:?} pin_row={:?}",
                    champ,
                    held,
                    spawn_build_names(bptr, blen, cat_base, cat_len),
                    crate::build_config::athlete_pin_row(champ)
                )
            });
        }
        // The pins for the game's own four slots.
        for si in 0..crate::build_config::game_slots() as u8 {
            if (si as u64) >= blen {
                break;
            }
            if crate::build_config::pinned_key_raw(champ, si as usize).is_none() {
                continue;
            }
            // By key, vanilla included: name scan + recipe validation.
            let idx =
                slot_n_catalog_index(champ, si, |key| scan_catalog_index(cat_base, cat_len, key));
            let Some(t) = idx else {
                continue;
            };
            if cat_len > 0 && t < cat_len {
                let here = rd_u64(bptr + (si as usize) * 8);
                if here != t {
                    // The engine may target the pinned item (or, for boots,
                    // another pair) in another slot. Nothing is bought yet, so
                    // swap rather than duplicate, unless the player pinned that
                    // slot too.
                    let pin_boots = spawn_is_boots(cat_base, cat_len, t);
                    let elsewhere = (0..blen as usize).filter(|&j| j != si as usize).find(|&j| {
                        let there = rd_u64(bptr + j * 8);
                        (there == t || (pin_boots && spawn_is_boots(cat_base, cat_len, there)))
                            && spawn_pin_at(champ, cat_base, cat_len, j) != Some(there)
                    });
                    if let Some(j) = elsewhere {
                        wr_u64(bptr + j * 8, here);
                    } else if !pin_boots && spawn_is_boots(cat_base, cat_len, here) {
                        // The pin covers Smart Builds' boots (rule 7): unless
                        // the player pinned a pair, move them where the rule
                        // would (`displaced_boots_slot`).
                        let player_boots = (0..crate::build_config::picker_slots()).any(|j| {
                            spawn_pin_at(champ, cat_base, cat_len, j)
                                .is_some_and(|pin| spawn_is_boots(cat_base, cat_len, pin))
                        });
                        let free = displaced_boots_slot(champ, si as usize, blen as usize, true);
                        if let (false, Some(j)) = (player_boots, free) {
                            wr_u64(bptr + j * 8, here);
                        }
                    }
                    wr_u64(bptr + (si as usize) * 8, t);
                }
            }
        }
        // Boots pinned in the 5th or 6th replace the engine's pair now, so the
        // build holds one pair, bought when the engine's would have been;
        // `pin_placed_by_engine` then drops the later pin.
        if cat_len > 0 {
            let planted = (blen as usize).min(crate::build_config::game_slots());
            let pinned_boots = (planted..crate::build_config::picker_slots())
                .filter_map(|j| spawn_pin_at(champ, cat_base, cat_len, j))
                .find(|&pin| spawn_is_boots(cat_base, cat_len, pin));
            if let Some(pin) = pinned_boots {
                for k in 0..blen as usize {
                    let there = rd_u64(bptr + k * 8);
                    if there != pin
                        && crate::build_config::pinned_key_raw(champ, k).is_none()
                        && spawn_is_boots(cat_base, cat_len, there)
                    {
                        wr_u64(bptr + k * 8, pin);
                    }
                }
            }
        }
        crate::own_team_log::line(|| {
            format!(
                "spawn: {} final={:?}",
                champ,
                spawn_build_names(bptr, blen, cat_base, cat_len)
            )
        });
    }));
    0 // the stub ignores the return value
}
// Hands rule 18 (`crate::route_choice`) the champion `athlete` plays and its
// side in the match being spawned. Reads are VEH-guarded, since this runs for
// every athlete of every match.
unsafe fn spawn_note_lineup(game: usize, athlete: usize) {
    if !ROUTE_CHOICE {
        return;
    }
    let Some(provider) = safe_read_u64(game + O_GAME_PROVIDER) else {
        return;
    };
    if provider < 0x10000 || provider >= 0x0000_8000_0000_0000 {
        return;
    }
    let mut name = [0u8; CHAMP_NAME_MAX];
    let (Some(seed), Some(side), Some(len)) = (
        safe_read_u64(provider as usize + O_PROVIDER_SEED),
        safe_read_u64(athlete + O_ATHLETE_TEAM),
        athlete_champion(athlete, &mut name),
    ) else {
        return;
    };
    crate::route_choice::note_spawn(seed, side, &String::from_utf8_lossy(&name[..len]));
}
// Where Smart Builds' boots in slot `si` go when a pin lands there: the next
// slot no pin holds, else `None` when an open 5th or 6th will get them as it
// grows (`extra_slot_boots`), else the first slot if unbought (`first_open`)
// and unpinned.
fn displaced_boots_slot(champ: &str, si: usize, len: usize, first_open: bool) -> Option<usize> {
    let open = |j: usize| crate::build_config::pinned_key_raw(champ, j).is_none();
    if let Some(j) = (si + 1..len).find(|&j| open(j)) {
        return Some(j);
    }
    if builds_grow_past_four() && (len..crate::build_config::picker_slots()).any(open) {
        return None;
    }
    (first_open && si != 0 && open(0)).then_some(0)
}

// Whether catalog entry `index` is a pair of boots, for `cap_spawn`, which
// holds the catalog base and length rather than a buy context.
unsafe fn spawn_is_boots(cat_base: usize, cat_len: u64, index: u64) -> bool {
    catalog_name_in(cat_base, cat_len, index)
        .is_some_and(|name| crate::smart_builds::is_boots(&name))
}

// The athlete's build as catalog names, for the `own_team_log` test log.
// `None` for an entry the catalog does not name.
unsafe fn spawn_build_names(
    bptr: usize,
    blen: u64,
    cat_base: usize,
    cat_len: u64,
) -> Vec<Option<String>> {
    (0..blen as usize)
        .map(|j| catalog_name_in(cat_base, cat_len, rd_u64(bptr + j * 8)))
        .collect()
}

// Swaps the pin-free build the stable hook gave this athlete for the pin-aware
// one it recorded under `own_team_only`
// (`item_build_hook::remember_pinned_build`). Writes nothing unless the athlete
// still holds exactly the recorded build and every pinned item resolves.
unsafe fn spawn_paste_pinned_build(
    champ: &str,
    bptr: usize,
    blen: u64,
    cat_base: usize,
    cat_len: u64,
) {
    let held: Option<Vec<String>> = (0..blen as usize)
        .map(|j| catalog_name_in(cat_base, cat_len, rd_u64(bptr + j * 8)))
        .collect();
    let Some(held) = held else {
        return;
    };
    let row = crate::build_config::athlete_pin_row(champ);
    let Some(pinned) = crate::build_config::pinned_build(champ, &row, &held) else {
        return;
    };
    let indices: Option<Vec<u64>> = pinned
        .iter()
        .map(|key| scan_catalog_index(cat_base, cat_len, key.as_bytes()))
        .collect();
    let Some(indices) = indices.filter(|indices| indices.len() == blen as usize) else {
        return;
    };
    for (j, index) in indices.into_iter().enumerate() {
        wr_u64(bptr + j * 8, index);
    }
}

// The player's pin for build slot `slot`, as a catalog index, for `cap_spawn`.
unsafe fn spawn_pin_at(champ: &str, cat_base: usize, cat_len: u64, slot: usize) -> Option<u64> {
    slot_n_catalog_index(champ, slot as u8, |key| {
        scan_catalog_index(cat_base, cat_len, key)
    })
}

fn install_spawn_hook() {
    if !SPAWN_INJECT_ENABLED {
        return;
    } // a sealed hook is not installed at all
    let state = SPAWN_INSTALLED.load(Ordering::Relaxed);
    if state == 1 {
        return;
    }
    // See `install_retry_due`.
    static RETRY: AtomicU64 = AtomicU64::new(0);
    if state == 2 && !install_retry_due(&RETRY) {
        return;
    }
    // The r11 tail preserves rax, which 0.5.2's relocated `mov eax,frame`
    // needed.
    let r = unsafe {
        install_detour_r11(
            SPAWN_RVA,
            SPAWN_ORIG_LEN,
            cap_spawn as *const () as usize,
            &SPAWN_PROLOGUE,
        )
    };
    SPAWN_INSTALLED.store(if r.is_ok() { 1 } else { 2 }, Ordering::Relaxed);
    crate::own_team_log::line(|| format!("spawn hook install @ {SPAWN_RVA:#x}: {r:?}"));
}

// Frames between retries of a hook install that has not succeeded.
const INSTALL_RETRY_FRAMES: u64 = 60;

// Whether a failed installer should retry this frame. A failed install takes
// the loader and address-space locks each time, and after a game update every
// stale RVA fails, so retries wait [`INSTALL_RETRY_FRAMES`] frames.
fn install_retry_due(tick: &AtomicU64) -> bool {
    tick.fetch_add(1, Ordering::Relaxed) % INSTALL_RETRY_FRAMES == 0
}

unsafe fn install_detour_generic(
    rva: usize,
    orig_len: usize,
    cap_fn: usize,
    prologue: &[u8],
) -> Result<usize, &'static str> {
    // Cached: the raw `GetModuleHandleW` takes the loader lock.
    let base = exe_base_addr();
    if base == 0 {
        return Err("module 0");
    }
    let fn_addr = base + rva;
    if !readable(fn_addr, orig_len + 4) {
        return Err("unreadable");
    }
    // Chain hooking: when the entry already holds a foreign hook (`movabs
    // rax,tgt; jmp rax`), chain to it and skip the prologue check.
    let mut cur = [0u8; 12];
    core::ptr::copy_nonoverlapping(fn_addr as *const u8, cur.as_mut_ptr(), 12);
    let foreign_tgt: usize =
        if cur[0] == 0x48 && cur[1] == 0xb8 && cur[10] == 0xff && cur[11] == 0xe0 {
            usize::from_le_bytes(cur[2..10].try_into().unwrap())
        } else {
            0
        };
    let chained = foreign_tgt >= 0x10000;
    // The prologue check against a wrong RVA, unless chaining.
    if !chained {
        for i in 0..prologue.len() {
            if *((fn_addr + i) as *const u8) != prologue[i] {
                return Err("prologue mismatch");
            }
        }
    }
    const MEM_CR: u32 = 0x1000 | 0x2000;
    const RWX: u32 = 0x40;
    let stub = VirtualAlloc(0, 256, MEM_CR, RWX);
    if stub == 0 {
        return Err("VirtualAlloc");
    }
    let ret_addr = fn_addr + orig_len;
    // Bisection aid: the original instructions and a return only, no capture.
    if TRAMPOLINE_DEBUG_PASSTHROUGH {
        let mut s: Vec<u8> = Vec::new();
        let mut orig = vec![0u8; orig_len];
        core::ptr::copy_nonoverlapping(fn_addr as *const u8, orig.as_mut_ptr(), orig_len);
        s.extend_from_slice(&orig);
        s.extend_from_slice(&[0x48, 0xb8]);
        s.extend_from_slice(&ret_addr.to_le_bytes());
        s.extend_from_slice(&[0xff, 0xe0]);
        core::ptr::copy_nonoverlapping(s.as_ptr(), stub as *mut u8, s.len());
        let mut patch = vec![0x90u8; orig_len];
        patch[0] = 0x48;
        patch[1] = 0xb8;
        patch[2..10].copy_from_slice(&stub.to_le_bytes());
        patch[10] = 0xff;
        patch[11] = 0xe0;
        let mut old: u32 = 0;
        if VirtualProtect(fn_addr, orig_len, RWX, &mut old) == 0 {
            return Err("VirtualProtect");
        }
        core::ptr::copy_nonoverlapping(patch.as_ptr(), fn_addr as *mut u8, orig_len);
        VirtualProtect(fn_addr, orig_len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), fn_addr, orig_len);
        return Ok(stub);
    }
    let mut s: Vec<u8> = Vec::new();
    // Pushes r12 rsi rdi rbx r11 r10 r9 r8 rdx rcx, so rcx is saved+0 and r12
    // saved+0x48. Entry rsp is not captured into r10, which the relocated
    // instructions save.
    s.extend_from_slice(&[
        0x41, 0x54, 0x56, 0x57, 0x53, 0x41, 0x53, 0x41, 0x52, 0x41, 0x51, 0x41, 0x50, 0x52, 0x51,
    ]);
    s.extend_from_slice(&[0x48, 0x89, 0xe1]); // mov rcx, rsp (saved=arg1)
    s.extend_from_slice(&[0x48, 0x89, 0xe3]); // mov rbx, rsp (alignment-restore holder, preserved across cap_fn)
    s.extend_from_slice(&[0x48, 0x83, 0xe4, 0xf0]); // and rsp, -16 (16-byte alignment fix for a mid-function entry)
    s.extend_from_slice(&[0x48, 0x83, 0xec, 0x20]); // sub rsp, 0x20 (shadow)
    s.extend_from_slice(&[0x48, 0xb8]);
    s.extend_from_slice(&cap_fn.to_le_bytes()); // movabs rax, cap_fn
    s.extend_from_slice(&[0xff, 0xd0]); // call rax
    s.extend_from_slice(&[0x48, 0x89, 0xdc]); // mov rsp, rbx (restore alignment)
                                              // pop rcx rdx r8 r9 r10 r11 rbx rdi rsi r12  (reverse of the pushes)
    s.extend_from_slice(&[
        0x59, 0x5a, 0x41, 0x58, 0x41, 0x59, 0x41, 0x5a, 0x41, 0x5b, 0x5b, 0x5f, 0x5e, 0x41, 0x5c,
    ]);
    if chained {
        // Chaining: skip the original prologue and jump to the foreign stub,
        // which runs it and returns into the function.
        s.extend_from_slice(&cur); // = 48 b8 <foreign_tgt> ff e0
    } else {
        let mut orig = vec![0u8; orig_len]; // copy the original (position-independent) instructions to execute
        core::ptr::copy_nonoverlapping(fn_addr as *const u8, orig.as_mut_ptr(), orig_len);
        s.extend_from_slice(&orig);
        s.extend_from_slice(&[0x48, 0xb8]);
        s.extend_from_slice(&ret_addr.to_le_bytes()); // movabs rax, ret_addr
        s.extend_from_slice(&[0xff, 0xe0]); // jmp rax
    }
    core::ptr::copy_nonoverlapping(s.as_ptr(), stub as *mut u8, s.len());
    // Patch: movabs rax, stub; jmp rax (12B) + NOP padding
    let mut patch = vec![0x90u8; orig_len];
    patch[0] = 0x48;
    patch[1] = 0xb8;
    patch[2..10].copy_from_slice(&stub.to_le_bytes());
    patch[10] = 0xff;
    patch[11] = 0xe0;
    let mut old: u32 = 0;
    if VirtualProtect(fn_addr, orig_len, RWX, &mut old) == 0 {
        return Err("VirtualProtect");
    }
    core::ptr::copy_nonoverlapping(patch.as_ptr(), fn_addr as *mut u8, orig_len);
    VirtualProtect(fn_addr, orig_len, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), fn_addr, orig_len);
    Ok(stub)
}

// The rax-preserving variant of [`install_detour_generic`]: the tail jumps
// through r11, so a relocated `mov eax,frame` survives into chkstk. Foreign
// hooks are not chained.
unsafe fn install_detour_r11(
    rva: usize,
    orig_len: usize,
    cap_fn: usize,
    prologue: &[u8],
) -> Result<usize, &'static str> {
    // Cached — see `install_detour_generic`.
    let base = exe_base_addr();
    if base == 0 {
        return Err("module 0");
    }
    if orig_len < 12 {
        return Err("orig_len<12");
    } // the entry patch is 12B (movabs+jmp)
    let fn_addr = base + rva;
    if !readable(fn_addr, orig_len + 4) {
        return Err("unreadable");
    }
    if *(fn_addr as *const u8) == 0x48 && *((fn_addr + 1) as *const u8) == 0xb8 {
        return Err("foreign hook");
    }
    for i in 0..prologue.len() {
        if *((fn_addr + i) as *const u8) != prologue[i] {
            return Err("prologue mismatch");
        }
    }
    const MEM_CR: u32 = 0x1000 | 0x2000;
    const RWX: u32 = 0x40;
    let stub = VirtualAlloc(0, 256, MEM_CR, RWX);
    if stub == 0 {
        return Err("VirtualAlloc");
    }
    let ret_addr = fn_addr + orig_len;
    let mut s: Vec<u8> = Vec::new();
    // push r12 rsi rdi rbx r11 r10 r9 r8 rdx rcx (same layout as generic = compatible saved indices)
    s.extend_from_slice(&[
        0x41, 0x54, 0x56, 0x57, 0x53, 0x41, 0x53, 0x41, 0x52, 0x41, 0x51, 0x41, 0x50, 0x52, 0x51,
    ]);
    s.extend_from_slice(&[0x48, 0x89, 0xe1]); // mov rcx, rsp
    s.extend_from_slice(&[0x48, 0x89, 0xe3]); // mov rbx, rsp
    s.extend_from_slice(&[0x48, 0x83, 0xe4, 0xf0]); // and rsp, -16
    s.extend_from_slice(&[0x48, 0x83, 0xec, 0x20]); // sub rsp, 0x20
    s.extend_from_slice(&[0x48, 0xb8]);
    s.extend_from_slice(&cap_fn.to_le_bytes());
    s.extend_from_slice(&[0xff, 0xd0]); // call rax
    s.extend_from_slice(&[0x48, 0x89, 0xdc]); // mov rsp, rbx
    s.extend_from_slice(&[
        0x59, 0x5a, 0x41, 0x58, 0x41, 0x59, 0x41, 0x5a, 0x41, 0x5b, 0x5b, 0x5f, 0x5e, 0x41, 0x5c,
    ]);
    let mut orig = vec![0u8; orig_len];
    core::ptr::copy_nonoverlapping(fn_addr as *const u8, orig.as_mut_ptr(), orig_len);
    s.extend_from_slice(&orig); // re-execute the original instructions (this is where rax = frame size is set)
    s.extend_from_slice(&[0x49, 0xbb]);
    s.extend_from_slice(&ret_addr.to_le_bytes()); // movabs r11, ret_addr
    s.extend_from_slice(&[0x41, 0xff, 0xe3]); // jmp r11  (rax preserved)
    core::ptr::copy_nonoverlapping(s.as_ptr(), stub as *mut u8, s.len());
    let mut patch = vec![0x90u8; orig_len];
    patch[0] = 0x48;
    patch[1] = 0xb8;
    patch[2..10].copy_from_slice(&stub.to_le_bytes());
    patch[10] = 0xff;
    patch[11] = 0xe0;
    let mut old: u32 = 0;
    if VirtualProtect(fn_addr, orig_len, RWX, &mut old) == 0 {
        return Err("VirtualProtect");
    }
    core::ptr::copy_nonoverlapping(patch.as_ptr(), fn_addr as *mut u8, orig_len);
    VirtualProtect(fn_addr, orig_len, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), fn_addr, orig_len);
    Ok(stub)
}

// ===========================================================================
//  SDK lifecycle
// ===========================================================================

// Every client frame, from `driver::post_update`.
fn tactics_post_update(client: &mut StableClient<'_>, in_game: bool) {
    {
        // The buy detour as well: a multiplayer guest runs no server of its
        // own, so `on_server_start` never installs it there, and the guest's
        // copy of a match would never grow builds past four. One atomic load
        // once in.
        install_replace_4th();
        install_launcher_hook();
        install_seed_ctor_hook();
        install_spawn_hook();
        install_route_hook();
        heal_shield::install();
        vanilla_removal::install();
        // The player's team id, for team scoping.
        if let (true, Some(pid)) = (in_game, client.player_team_id()) {
            // `player_team_id()` reads 0 or -1 at times, 0 throughout comp
            // tests, and a 0 publishes team 0's lineup as mine. So only 0..9999
            // is stored, a 0 never replaces a non-zero id, and 0s during tests
            // are ignored (`COMPTEST_MATCH` hangs on stale 0.5.3 retaddrs,
            // hence `build_config::training_match`).
            let in_comptest =
                COMPTEST_MATCH.load(Ordering::Relaxed) || crate::build_config::training_match();
            let pu = pid as u64;
            // Counts 0 reports outside tests, so a save whose team id really is
            // 0 is trusted after a while (`trust` below).
            let ct_ctx = in_comptest;
            if pu == 0 && !ct_ctx {
                // an observation of 0 unrelated to comp test
                PID_ZERO_CLEAN.fetch_add(1, Ordering::Relaxed);
            }
            if pu != u64::MAX && pu < 10000 && !(pu == 0 && ct_ctx) {
                if pu != 0 {
                    PLAYER_TEAM_ID.store(pu, Ordering::Relaxed);
                    PID_NONZERO_SEEN.store(1, Ordering::Relaxed);
                } else if PID_NONZERO_SEEN.load(Ordering::Relaxed) == 0 {
                    PLAYER_TEAM_ID.store(0, Ordering::Relaxed);
                }
            }
            // Publish my team's athlete ids for the spawn hook: everyone under
            // contract (`roster_scan_step`) plus the last starting five,
            // refreshed every `ROSTER_POLL` frames.
            {
                const ROSTER_POLL: u64 = 120; // frames
                let n = ROSTER_TICK.fetch_add(1, Ordering::Relaxed);
                let known = PLAYER_TEAM_ID.load(Ordering::Relaxed);
                let valid = known != u64::MAX && known < 10000;
                // Every frame: the contract scan reads a few records at a time.
                let scanned = valid && roster_scan_step(client, known as usize);
                if valid && (n % ROSTER_POLL == 0 || scanned) {
                    // The contracted roster, with the last starting five as a
                    // floor.
                    let starting = stable_last_starting(client, known as usize);
                    let roster = contracted_roster(known as usize);
                    let mut my = starting.clone();
                    my.extend(roster.iter().copied());
                    // A team id of 0 is withheld (the team gate stays closed)
                    // until 0 has been seen for 600 frames outside tests, so a
                    // test-only session never publishes team 0.
                    let trust = known != 0 || PID_ZERO_CLEAN.load(Ordering::Relaxed) >= 600;
                    crate::own_team_log::on_change("roster", {
                        let mut ids: Vec<u64> = starting.iter().copied().collect();
                        ids.sort_unstable();
                        format!(
                            "pid_raw={} team_id={} trust={} last_starting={:?} contracted_n={} published_n={} comptest={}",
                            pid,
                            known,
                            trust,
                            ids,
                            roster.len(),
                            MY_ATH_N.load(Ordering::Relaxed),
                            in_comptest
                        )
                    });
                    if !my.is_empty() && trust {
                        publish_my_athletes(my);
                    }
                }
            }
        }
    }
}

// Server start, from `driver::on_server_start`.
fn tactics_on_server_start() {
    // Session boundary: the item network belongs to the save that was just
    // left, and its picks were made for that save's matches.
    NETWORK_AGENT.store(0, Ordering::Relaxed);
    network_picks_forget();
    install_replace_4th();
    install_launcher_hook();
    install_seed_ctor_hook();
    install_spawn_hook();
    install_route_hook();
    heal_shield::install();
    vanilla_removal::install();
}

fn tactics_before_management_tick() {
    install_replace_4th(); // idempotent
}

// ===========================================================================
//  Roster reads through the stable client
// ===========================================================================

// Athlete ids of `team_id`'s starting five; empty when unreadable, which the
// caller takes as nothing to publish.
fn stable_last_starting(
    client: &StableClient<'_>,
    team_id: usize,
) -> std::collections::HashSet<u64> {
    let mut out = std::collections::HashSet::new();
    let Some(json) = client.record_get_json(RecordKindV1::Team, team_id, "last_starting") else {
        return out;
    };
    let Ok(serde_json::Value::Array(slots)) = serde_json::from_str::<serde_json::Value>(&json) else {
        return out;
    };
    for id in slots.iter().filter_map(serde_json::Value::as_f64) {
        if id >= 0.0 {
            out.insert(id as u64);
        }
    }
    out
}

// ── The contracted roster ──────────────────────────────────────────────
//
// Everyone under contract with the player's team, read off each athlete
// record's `contract`. `last_starting` alone is empty until the team has
// played, so a new save's first match would spawn before anything was
// published.
//
// A read costs 0.1-0.2 ms, so a pass is spread over frames
// ([`ROSTER_SCAN_BATCH`]) and repeated only when the in-game day changes, at
// most every [`ROSTER_RESCAN_FRAMES`].

// Athlete records [`roster_scan_step`] reads per frame: under 3 ms a frame and
// about a second a pass (0.6.2).
const ROSTER_SCAN_BATCH: usize = 16;
// Frames (~10 s) a finished pass waits before a day change starts another.
const ROSTER_RESCAN_FRAMES: u64 = 600;

type GameDay = Option<(i32, u32, u32)>;

#[derive(Default)]
struct RosterScan {
    team: usize,
    // The athlete records this pass walks, and how far it has got.
    ids: Vec<usize>,
    next: usize,
    found: std::collections::HashSet<u64>,
    // Time spent reading, summed over the frames of this pass.
    work: std::time::Duration,
    frames: u64,
    // One contract fragment, logged once so the shape can be checked.
    sample: Option<String>,
    // The last finished pass, and what has happened since.
    done: Option<std::collections::HashSet<u64>>,
    day: GameDay,
    idle_frames: u64,
}

static ROSTER_SCAN: Mutex<Option<RosterScan>> = Mutex::new(None);

// Advances the contracted-roster scan for `team_id` by one frame. True on
// the frame a pass finishes, so the caller can publish at once rather than
// on its next poll.
fn roster_scan_step(client: &StableClient<'_>, team_id: usize) -> bool {
    let mut guard = ROSTER_SCAN.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().map_or(true, |scan| scan.team != team_id) {
        *guard = Some(RosterScan {
            team: team_id,
            ..RosterScan::default()
        });
    }
    let Some(scan) = guard.as_mut() else {
        return false;
    };
    if scan.next >= scan.ids.len() {
        scan.idle_frames += 1;
        let day: GameDay = client.game_time().map(|(y, m, d, _, _)| (y, m, d));
        let due =
            scan.done.is_none() || (scan.day != day && scan.idle_frames >= ROSTER_RESCAN_FRAMES);
        if !due {
            return false;
        }
        let ids = client.record_ids(RecordKindV1::Athlete);
        if ids.is_empty() {
            return false; // the save is still loading
        }
        scan.ids = ids;
        scan.next = 0;
        scan.found.clear();
        scan.work = std::time::Duration::ZERO;
        scan.frames = 0;
        scan.day = day;
    }
    let started = std::time::Instant::now();
    let end = (scan.next + ROSTER_SCAN_BATCH).min(scan.ids.len());
    for &id in &scan.ids[scan.next..end] {
        let Some(json) = client.record_get_json(RecordKindV1::Athlete, id, "contract") else {
            continue;
        };
        let team = contract_team_id(&json);
        if scan.sample.is_none() && team.is_some() {
            scan.sample = Some(json.chars().take(200).collect());
        }
        if team == Some(team_id) {
            scan.found.insert(id as u64);
        }
    }
    scan.next = end;
    scan.work += started.elapsed();
    scan.frames += 1;
    if scan.next < scan.ids.len() {
        return false;
    }
    crate::own_team_log::line(|| {
        format!(
            "roster scan: team {team_id} day {:?}: {} of {} athletes under contract \
             ({:.1} ms over {} frames); sample contract: {}",
            scan.day,
            scan.found.len(),
            scan.ids.len(),
            scan.work.as_secs_f64() * 1000.0,
            scan.frames,
            scan.sample.as_deref().unwrap_or("(none)")
        )
    });
    scan.done = Some(std::mem::take(&mut scan.found));
    scan.idle_frames = 0;
    true
}

// The last finished pass of [`roster_scan_step`] for `team_id`; empty until
// one has finished.
fn contracted_roster(team_id: usize) -> std::collections::HashSet<u64> {
    let guard = ROSTER_SCAN.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .filter(|scan| scan.team == team_id)
        .and_then(|scan| scan.done.clone())
        .unwrap_or_default()
}

// The team a serialized `contract` is with: its first `team_id`, or `None`
// for a free agent (whose `requests` can hold other teams' ids).
fn contract_team_id(json: &str) -> Option<usize> {
    if json.contains("FreeAgent") {
        return None;
    }
    let key = "\"team_id\"";
    let rest = json[json.find(key)? + key.len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

// The buy hook on `buy_item`. Since 0.8.0-beta it returns its pick through a
// hidden pointer in rcx ({tag, value, index}), so every argument moved one slot:
// r9 = athlete, [rsp_entry+0x28] = provider, [rsp_entry+0x38] = the context,
// ctx+0x30 = catalog (through 0.7.4: r8 athlete, r9 provider, ctx at +0x30,
// the index out in rdx). Since 0.6.3 it is reached
// through slot +0x80 of the `run_tick` vtable; not the 189-byte "anything to
// buy" test with the same `cmp qword [r8+<build len>],0` head, which takes the
// Game in r9.
const RVA_BUY_ITEM: usize = 0x126ee80; // 0.8.0 (0.8.0-beta: 0x10acb50, 0.7.4: 0x10c19c0); the picker's caller at +0xe2, 377 bytes (0.8.0-beta: 398, at +0xff). Same prologue and argument slots; its first callee now reads [rdx+0x3e48] (0.8.0-beta: 0x3be0).
const BUY_PROLOGUE: [u8; 16] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58,
]; // 0.7.2..0.8.0: push r15/r14/r13/r12/rsi/rdi/rbp/rbx; sub rsp,0x58, 16B, all the trampoline relocates (`install_replace_4th`). 0.7.1: no rbp, sub 0x50, 15B
// Where buy_item's inputs arrive (0.8.0-beta and 0.8.0; see above).
const BUY_SAVED_ATHLETE: usize = 3; // r9 (through 0.7.4: r8, 2)
const BUY_ENTRY_PROVIDER: usize = 0x28; // stack (through 0.7.4: r9)
const BUY_ENTRY_CTX: usize = 0x38; // stack (through 0.7.4: 0x30)
static BUY_PROBE_INSTALLED: AtomicU64 = AtomicU64::new(0);

#[inline]
unsafe fn rd_u64(p: usize) -> u64 {
    std::ptr::read_unaligned(p as *const u64)
}
#[inline]
unsafe fn wr_u64(p: usize, v: u64) {
    std::ptr::write_unaligned(p as *mut u64, v);
}

// The item network's scorer, called directly for the 5th and 6th item
// (`network_pick`): rcx net, rdx lineup ([rdx+lane*8] the champion, +0x28 on
// the five enemies with 9999 for nobody, [rdx+0x50] the lane, which panics
// above 4), r8/r9 the build slice, [rsp+0x20] a noise flag; xmm0 the score.
//
// Found as the scoring callee of the beam search the hook.rs target calls. A
// sibling function trains the weights, so a score is only good when it was
// asked for (`NETWORK_PICKS`).
// 0.8.0: 0x1684510 (1106 bytes; 0.8.0-beta: 0x1a24c10, 1090), the only function that names the five
// features) takes a new argument list (rcx, rdx a count it allocates rdx*4
// bytes for, r8d a flag, r9 the lineup, the build slice on the stack) and
// was NOT migrated: `ItemNetFn` is 0.7.4's. The prologue below is 0.7.4's
// (`sub rsp,0xd8`; the beta's is 0xa8), so `itemnet_addr_valid` fails on
// purpose and the 5th/6th picks fall back to a rule-accepted final.
const ITEMNET_FORWARD_RVA: usize = 0x1684510; // 0.8.0, contract NOT migrated (0.8.0-beta: 0x1a24c10, 0.7.4: 0x18cb070)
// The eight pushes and `sub rsp, 0xd8`. The pushes alone open thousands of
// functions; the frame size is what makes a stale address fail this.
const ITEMNET_FORWARD_PROLOGUE: [u8; 19] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xd8,
    0x00, 0x00, 0x00,
];
type ItemNetFn = unsafe extern "C" fn(usize, usize, *const u64, u64, u8) -> f32;
// The agent `hook::detour` was last handed, exactly as it came: the network
// the 5th and 6th item are scored with ([`network_pick`]), which proves it
// before every pick ([`network_ready`]).
static NETWORK_AGENT: AtomicU64 = AtomicU64::new(0);
// Most weights [`network_ready`] accepts. The network has 16384.
const NETWORK_WEIGHTS_MAX: usize = 1 << 20;
// Whether `net` can be handed to `itemnet_forward`: a readable weight array of
// the length the network states. The function bounds-checks every index against
// that count itself.
unsafe fn network_ready(net: usize) -> bool {
    if net < 0x10000 || !readable(net, 0x20) {
        return false;
    }
    let weights = rd_u64(net + 0x8) as usize;
    let count = rd_u64(net + 0x10) as usize;
    weights >= 0x10000 && (1..=NETWORK_WEIGHTS_MAX).contains(&count) && readable(weights, count * 4)
}
static ITEMNET_VALID: AtomicU64 = AtomicU64::new(0); // 0 = unchecked, 1 = valid, 2 = invalid
unsafe fn itemnet_addr_valid() -> bool {
    match ITEMNET_VALID.load(Ordering::Relaxed) {
        1 => return true,
        2 => return false,
        _ => {}
    }
    let fa = exe_base_addr() + ITEMNET_FORWARD_RVA;
    let len = ITEMNET_FORWARD_PROLOGUE.len();
    let ok = readable(fa, len)
        && std::slice::from_raw_parts(fa as *const u8, len) == ITEMNET_FORWARD_PROLOGUE.as_slice();
    ITEMNET_VALID.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
    ok
}
const SHADOW_CALL_NAMES: bool = true; // gate on the name getter shadow-calls (an AV risk)

// A start offset spread deterministically by champion name (FNV-1a), so a
// candidate walk does not hand every champion the same answer and a replay
// matches the match.
fn champ_spread(champ: &str, modulo: usize) -> usize {
    if modulo == 0 {
        return 0;
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in champ.as_bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    (h % modulo as u64) as usize
}

// The first free final that `matches`, from a champion-spread offset so the
// league does not converge on one stand-in. Free means unclaimed by earlier
// slots (`taken`) and in this match's catalog with a recipe.
unsafe fn pick_candidate(
    ctx: usize,
    wanted: u64,
    taken: &[u64],
    champ: &str,
    matches: impl Fn(&str) -> bool,
) -> Option<u64> {
    let candidates = auto_cands();
    let start = champ_spread(champ, candidates.len());
    for step in 0..candidates.len() {
        let id = candidates[(start + step) % candidates.len()];
        let Some(key) = item_id_to_key(id) else {
            continue;
        };
        if !matches(&key) {
            continue;
        }
        let Some(index) = scan_idx_cached(ctx, key.as_bytes()) else {
            continue;
        };
        if index != wanted && !taken.contains(&index) {
            return Some(index);
        }
    }
    None
}

// Item game id -> key (0..29 vanilla, 30+ mod items).
fn item_id_to_key(id: u64) -> Option<String> {
    if (id as usize) < VANILLA_KEYS.len() {
        return Some(VANILLA_KEYS[id as usize].to_string());
    }
    let reg = MOD_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    reg.get((id as usize).checked_sub(30)?).cloned()
}
// Whether the buy build `Vec` is grown from the engine's four to
// `build_config::picker_slots()`. Every grow goes through `realloc_ok`, since a
// stale `RVA_REALLOC` crashes mid-match.
const BUILD_EXTEND_ENABLED: bool = true;
static AUTO_CANDS: Mutex<Option<std::sync::Arc<Vec<u64>>>> = Mutex::new(None);
fn auto_cands() -> std::sync::Arc<Vec<u64>> {
    {
        let g = AUTO_CANDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = g.as_ref() {
            return v.clone();
        } // Arc clone = refcount only (no data copy)
    }
    let mut v: Vec<u64> = VANILLA_FINAL.to_vec();
    for (id, _) in mod_final_opts_all() {
        v.push(id);
    }
    let arc = std::sync::Arc::new(v);
    *AUTO_CANDS.lock().unwrap_or_else(|e| e.into_inner()) = Some(arc.clone());
    arc
}

// ---------------------------------------------------------------------------
//  Build-slot lookups
// ---------------------------------------------------------------------------
//
// The pins from `item-builds.json`. The 5th and 6th always come through here,
// since the stable hook cannot reach them; the game's four only under
// `own_team_only`.

// The pinned item key for one build slot, normalized (radiant + alias) the way
// the item catalog is keyed.
fn slot_n_item_key(champ: &str, si: u8) -> Option<String> {
    crate::build_config::pinned_key(champ, si as usize)
}

// Catalog index of a slot's pin, by key through `lookup` (a name scan of the
// live catalog), never by id: the catalog grows and reorders with mods and
// saves. The normalized key is tried first (`bloodthirster` finds
// `warlords_final_judgement`), then the key as written.
fn slot_n_catalog_index(champ: &str, si: u8, lookup: impl Fn(&[u8]) -> Option<u64>) -> Option<u64> {
    let raw = crate::build_config::pinned_key_raw(champ, si as usize)?;
    slot_n_item_key(champ, si)
        .and_then(|key| lookup(key.as_bytes()))
        .or_else(|| lookup(raw.as_bytes()))
}

// Catalog index of the final named `want` that has a recipe (the game panics
// building one without), in the catalog at `base`/`len`. The same index space
// as the buy context's, so a build slot takes it as-is; cached in `SCAN_CACHE`.
unsafe fn scan_catalog_index(base: usize, len: u64, want: &[u8]) -> Option<u64> {
    if want.is_empty() || base < 0x10000 || len == 0 || len > 100000 {
        return None;
    }
    if let Some(index) = cached_catalog_index(base, len, want) {
        return index;
    }
    let res = scan_recipe_safe_in(base, len, want);
    // Read outside the lock: it calls into the game.
    let last = catalog_name_in(base, len, len - 1);
    let mut g = SCAN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let outer = g.get_or_insert_with(HashMap::new);
    if !outer.contains_key(&len) && outer.len() >= 16 {
        outer.clear(); // reset when too many catalogs (memory cap)
    }
    let cache = outer.entry(len).or_insert_with(|| CatalogCache {
        last,
        found: HashMap::new(),
    });
    if cache.found.len() < 256 {
        cache
            .found
            .insert(want.to_vec(), res.map(|i| i as i64).unwrap_or(-1));
    }
    res
}
// The scan behind [`scan_catalog_index`]: the first entry named `want`, if it
// has a recipe. Reads are VEH-guarded (`catalog_entry_named`), since
// `VirtualQuery` checks made a cold walk cost ~6 ms.
unsafe fn scan_recipe_safe_in(data: usize, len: u64, want: &[u8]) -> Option<u64> {
    if want.is_empty() || data < 0x10000 || len == 0 || len > 100000 {
        return None;
    }
    let i = (0..len).find(|&i| catalog_entry_named(data, len, i, want))?;
    // The recipe getter returns 0 for a base item, which the game would panic
    // building. Only the first entry with the name counts.
    let e = data + (i as usize) * 16;
    let edata = safe_read_u64(e)? as usize;
    let evt = safe_read_u64(e + 8)? as usize;
    let recfn = safe_read_u64(evt + 0x70)? as usize; // the recipe getter
    if !name_getter_ok(recfn) {
        return None;
    }
    let rf: unsafe extern "win64" fn(usize) -> usize = core::mem::transmute(recfn);
    (rf(edata) != 0).then_some(i)
}

// Name -> catalog index cache, keyed by catalog length, since every sim copy of
// a match builds its own catalog from the same item list. A hit is re-read by
// name before use and a miss trusted only while the catalog's last entry is
// unchanged; a failed check forgets that length's answers.
static SCAN_CACHE: Mutex<Option<HashMap<u64, CatalogCache>>> = Mutex::new(None);

// Cached lookups against every catalog of one length.
struct CatalogCache {
    // Name of the catalog's last entry when this cache was started — what a
    // cached miss is checked against.
    last: Option<String>,
    // Key -> catalog index, `-1` = not found / no recipe.
    found: HashMap<Vec<u8>, i64>,
}

// A cached answer for `want`, re-checked: `Some(Some(i))` a verified index,
// `Some(None)` a miss whose catalog still ends in the same entry, `None`
// nothing usable (scan). A failed check forgets the catalog's answers, so no
// stale miss outlives a stale hit.
unsafe fn cached_catalog_index(base: usize, len: u64, want: &[u8]) -> Option<Option<u64>> {
    let (cached, last) = {
        let g = SCAN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = g.as_ref()?.get(&len)?;
        (*cache.found.get(want)?, cache.last.clone())
    };
    let verified = if cached >= 0 {
        catalog_entry_named(base, len, cached as u64, want).then_some(Some(cached as u64))
    } else {
        last.is_some_and(|name| catalog_entry_named(base, len, len - 1, name.as_bytes()))
            .then_some(None)
    };
    if verified.is_none() {
        forget_catalog(len);
    }
    verified
}

// Whether catalog entry `idx` is named `want`. On the buy hot path, so it reads
// VEH-guarded and proves each name getter is code only once.
unsafe fn catalog_entry_named(data: usize, len: u64, idx: u64, want: &[u8]) -> bool {
    if idx >= len || data < 0x10000 {
        return false;
    }
    let e = data + (idx as usize) * 16;
    let (Some(edata), Some(evt)) = (safe_read_u64(e), safe_read_u64(e + 8)) else {
        return false;
    };
    let (edata, evt) = (edata as usize, evt as usize);
    if edata < 0x10000 || evt < 0x10000 {
        return false;
    }
    let Some(namefn) = safe_read_u64(evt + 0x58).map(|f| f as usize) else {
        return false;
    };
    if !name_getter_ok(namefn) {
        return false;
    }
    let f: unsafe extern "win64" fn(usize) -> usize = core::mem::transmute(namefn);
    let nobj = f(edata);
    if nobj < 0x10000 {
        return false;
    }
    let (Some(chars), Some(nlen)) = (safe_read_u64(nobj + 8), safe_read_u64(nobj + 0x10)) else {
        return false;
    };
    if chars < 0x10000 || nlen as usize != want.len() {
        return false;
    }
    let mut name = Vec::new();
    safe_read_bytes(chars as usize, want.len(), &mut name) && name == want
}

// Getter addresses already proven to be code. Sixteen, since the recipe getters
// share the ring with the name getters.
static NAME_GETTERS: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];
static NAME_GETTER_NEXT: AtomicUsize = AtomicUsize::new(0);

// Whether `namefn` (a name or recipe getter) is code ([`proven_code`]).
unsafe fn name_getter_ok(namefn: usize) -> bool {
    proven_code(&NAME_GETTERS, &NAME_GETTER_NEXT, namefn)
}

// Whether `f` is code, proving and remembering it in `ring` on first sight
// since `code_ptr_ok` is a syscall. The low-address test comes first because
// an empty slot is 0.
unsafe fn proven_code(ring: &[AtomicUsize], next: &AtomicUsize, f: usize) -> bool {
    if f < 0x10000 {
        return false;
    }
    if ring.iter().any(|g| g.load(Ordering::Relaxed) == f) {
        return true;
    }
    if !code_ptr_ok(f) {
        return false;
    }
    let slot = next.fetch_add(1, Ordering::Relaxed) % ring.len();
    ring[slot].store(f, Ordering::Relaxed);
    true
}

fn forget_catalog(len: u64) {
    if let Some(outer) = SCAN_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        outer.remove(&len);
    }
}

// VEH-guarded reads, not `readable`: the candidate searches call this once per
// candidate (see [`catalog_name_at`]).
unsafe fn scan_idx_cached(ctx: usize, want: &[u8]) -> Option<u64> {
    if ctx < 0x10000 {
        return None;
    }
    let coll = safe_read_u64(ctx + 0x30)? as usize; // the catalog collection
    if coll < 0x10000 {
        return None;
    }
    scan_catalog_index(
        safe_read_u64(coll + 8)? as usize,
        safe_read_u64(coll + 0x10)?,
        want,
    )
}

// What goes into build slot `si` when the `Vec` grows (4 and 5 are the 5th and
// 6th, 3 the 4th of a rare three-long build). A designated athlete
// (`buy_replace_ctx`'s team gate) gets its pin, everyone else and blank slots
// [`auto_extra_pick`], since the engine never plans these slots.
unsafe fn extra_slot_pick(
    ctx: usize,
    buyer: Buyer,
    champ: &str,
    si: usize,
    taken: &[u64],
    designate: bool,
) -> Option<u64> {
    designate
        .then(|| pinned_extra_slot(ctx, champ, si, taken))
        .flatten()
        .inspect(|_| picked_by("pin"))
        .or_else(|| {
            extra_slot_boots(ctx, champ, si, taken, designate).inspect(|_| picked_by("boots rule"))
        })
        .or_else(|| {
            let reserved = if designate {
                later_pins(ctx, champ, si + 1)
            } else {
                Vec::new()
            };
            // The player's first slot pinned: no jungle or World Atlas item
            // (Smart Builds rules 9 and 12).
            let first_pinned = designate
                && slot_n_catalog_index(champ, 0, |key| scan_idx_cached(ctx, key)).is_some();
            auto_extra_pick(ctx, buyer, champ, si, taken, &reserved, first_pinned)
        })
}

thread_local! {
    // How `extra_slot_pick` last filled a slot on this thread, for the Check
    // Tactics test log.
    static PICKED_BY: core::cell::Cell<&'static str> = const { core::cell::Cell::new("") };
}

fn picked_by(how: &'static str) {
    PICKED_BY.with(|picked| picked.set(how));
}

// Smart Builds' boots for the 5th or 6th slot, which the rule leaves here when
// pins hold slots 2-4 (`smart_builds::enforce`). Never over a pin or beside a
// pinned pair; the pair is the one the rule picked with the enemy lineup in
// view.
unsafe fn extra_slot_boots(
    ctx: usize,
    champ: &str,
    si: usize,
    taken: &[u64],
    designate: bool,
) -> Option<u64> {
    if !crate::build_config::smart_boots_enabled()
        || taken.iter().any(|&index| buy_is_boots(ctx, index))
    {
        return None;
    }
    if designate {
        let player_boots = (0..crate::build_config::picker_slots()).any(|j| {
            slot_n_catalog_index(champ, j as u8, |key| scan_idx_cached(ctx, key))
                .is_some_and(|pin| buy_is_boots(ctx, pin))
        });
        if player_boots || crate::build_config::pinned_key_raw(champ, si).is_some() {
            return None;
        }
    }
    let key = crate::build_config::rule_boots(champ).unwrap_or_else(|| {
        let role = crate::build_config::role_for_champion(champ);
        crate::smart_builds::boots_for(champ, role, &[]).to_string()
    });
    scan_idx_cached(ctx, key.as_bytes())
}

// The pinned item for build slot `si`, as a catalog index. Planted exactly as
// written: Smart Builds only ever rewrites the AI's picks, never the player's.
unsafe fn pinned_extra_slot(ctx: usize, champ: &str, si: usize, taken: &[u64]) -> Option<u64> {
    slot_n_catalog_index(champ, si as u8, |key| scan_idx_cached(ctx, key))
        .filter(|&t| !pin_placed_by_engine(ctx, champ, t, taken))
}

// Whether pinned item `t` already sits in an earlier slot because the engine
// put it there (slot 0 under `own_team_only`, or a blank slot), so planting it
// again would build it twice. A slot whose own pin is `t` is the player
// duplicating on purpose; boots count as placed when the engine holds any pair.
unsafe fn pin_placed_by_engine(ctx: usize, champ: &str, t: u64, taken: &[u64]) -> bool {
    let pin_boots = buy_is_boots(ctx, t);
    taken.iter().enumerate().any(|(j, &v)| {
        (v == t || (pin_boots && buy_is_boots(ctx, v)))
            && slot_n_catalog_index(champ, j as u8, |key| scan_idx_cached(ctx, key)) != Some(v)
    })
}

// Whether catalog index `index` is a pair of boots, on the buy path.
unsafe fn buy_is_boots(ctx: usize, index: u64) -> bool {
    catalog_name_at(ctx, index).is_some_and(|name| crate::smart_builds::is_boots(&name))
}

// The player's pins for build slots `from` onward, as catalog indices — slots
// not planted yet but already spoken for, which an automatic pick for an
// earlier slot must not duplicate or crowd out.
unsafe fn later_pins(ctx: usize, champ: &str, from: usize) -> Vec<u64> {
    (from..crate::build_config::picker_slots())
        .filter_map(|si| slot_n_catalog_index(champ, si as u8, |key| scan_idx_cached(ctx, key)))
        .collect()
}

// What the slots before this one have spent of the Smart Builds budgets; an
// index the scan cannot name adds nothing.
unsafe fn spent_budget(
    ctx: usize,
    fit: crate::smart_builds::Fit,
    taken: &[u64],
) -> crate::smart_builds::Budget {
    let keys: Vec<String> = taken
        .iter()
        .filter_map(|&index| catalog_name_at(ctx, index))
        .collect();
    crate::smart_builds::Budget::spent(keys.iter().map(String::as_str), fit)
}

// The athlete a build slot is being filled for, and the seed of its match.
#[derive(Clone, Copy)]
struct Buyer {
    athlete: usize,
    seed: u64,
}

// The automatic 5th and 6th item: the final the game's item network wants most
// on top of the build ([`network_pick`]), held to Smart Builds, with rule 17
// supports asked about their preferred items first. Without the network, the
// first final the rules accept from a champion-spread start, then any final;
// never one in `taken` or the later pins `reserved`, and no starter item when
// `first_pinned`.
unsafe fn auto_extra_pick(
    ctx: usize,
    buyer: Buyer,
    champ: &str,
    si: usize,
    taken: &[u64],
    reserved: &[u64],
    first_pinned: bool,
) -> Option<u64> {
    // `taken` stays the build in slot order, for the network; everything else
    // works from the whole build, pins still to come included.
    let spoken = [taken, reserved].concat();
    // What the champion may hold at all, toggle or not: the engine only offers
    // finals matching the champion's tags, and these slots are picked on its
    // behalf (as in `item_build_hook::score_item`).
    let fit = crate::smart_builds::fit(champ, crate::build_config::role_for_champion(champ));
    let suits = crate::smart_builds::Budget::empty(fit);
    // The build-wide rules too; a pinned first slot rules out the jungle and
    // World Atlas items (rules 9 and 12).
    let rule_fit = if first_pinned {
        fit.starter_slot_pinned()
    } else {
        fit
    };
    let budget = spent_budget(ctx, rule_fit, &spoken);
    // Rule 6 too: these slots are past the first two, where an early item
    // goes (supports are exempt).
    let allowed = |candidate: &str| {
        suits.rejects(candidate).is_none()
            && budget.rejects(candidate).is_none()
            && fit.fits_slot(candidate, si)
    };
    // Rule 17: a support that looks to the heal, shield and buff items first
    // takes these slots from them while one is left, by the network among those
    // alone, as a preference.
    let aid_first = |candidate: &str| fit.is_preferred_aid_item(candidate) && allowed(candidate);
    let preferred = if fit.prefers_aid_items() {
        network_pick(ctx, buyer, champ, si, taken, &spoken, &aid_first)
            .inspect(|_| picked_by("network, heal/shield/buff items first"))
            .or_else(|| {
                pick_candidate(ctx, u64::MAX, &spoken, champ, &aid_first)
                    .inspect(|_| picked_by("first heal/shield/buff item the rules allow"))
            })
    } else {
        None
    };
    preferred
        .or_else(|| {
            network_pick(ctx, buyer, champ, si, taken, &spoken, &allowed)
                .inspect(|_| picked_by("network"))
        })
        .or_else(|| {
            pick_candidate(ctx, u64::MAX, &spoken, champ, &allowed)
                .inspect(|_| picked_by("first the rules allow"))
        })
        // Last resort: any final, but never a jungle item off the jungle or a
        // starter item behind a pinned first slot.
        .or_else(|| {
            pick_candidate(ctx, u64::MAX, &spoken, champ, |candidate| {
                !(fit.off_role_jungle_item(candidate) || rule_fit.skips_starter(candidate))
            })
            .inspect(|_| picked_by("last resort, no rule held"))
        })
}

// What the item network's lineup table holds for a seat nobody is in.
const NET_NO_CHAMPION: u64 = 9999;

// The network's picks so far, `(seed, team, lane, slot)` -> item key. The
// network keeps training and a match is played more than once (in the
// background, then on screen), so a seat keeps its first answer or the watched
// match drifts from the recorded one.
static NETWORK_PICKS: Mutex<Option<HashMap<(u64, u64, u64, u64), String>>> = Mutex::new(None);

// Seats [`NETWORK_PICKS`] holds before it starts over: about eight hundred
// matches of ten athletes and two slots.
const NETWORK_PICKS_MAX: usize = 16384;

fn network_pick_recall(seat: (u64, u64, u64, u64)) -> Option<String> {
    let picks = NETWORK_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    picks.as_ref()?.get(&seat).cloned()
}

fn network_pick_remember(seat: (u64, u64, u64, u64), item: String) {
    let mut guard = NETWORK_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    let picks = guard.get_or_insert_with(HashMap::new);
    if picks.len() >= NETWORK_PICKS_MAX {
        picks.clear();
    }
    picks.entry(seat).or_insert(item);
}

// Drops every remembered pick: another save's matches reuse seeds.
fn network_picks_forget() {
    *NETWORK_PICKS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// The final the game's item network scores highest as this athlete's next item,
// among those `allowed` and not in `spoken`; `None` when it cannot be asked. A
// seat keeps its first answer ([`NETWORK_PICKS`]).
//
// One step of the engine's own beam search, but over Smart Builds' candidates,
// with only this champion in the lineup (the two enemy features sit out) and no
// boots in the build shown (the network has never seen a pair).
unsafe fn network_pick(
    ctx: usize,
    buyer: Buyer,
    champ: &str,
    si: usize,
    taken: &[u64],
    spoken: &[u64],
    allowed: &dyn Fn(&str) -> bool,
) -> Option<u64> {
    // Never in multiplayer: the network is the host server's and keeps
    // training, so a guest's game could not ask it the same question.
    if crate::multiplayer::active() {
        return None;
    }
    // The network indexes a five-entry table with the lane and panics past it.
    let lane = (safe_read_u64(buyer.athlete + O_ATHLETE_POS)? & 0xffff_ffff) as usize;
    if lane >= 5 {
        return None;
    }
    let team = safe_read_u64(buyer.athlete + O_ATHLETE_TEAM)?;
    let seat = (buyer.seed != 0).then_some((buyer.seed, team, lane as u64, si as u64));
    if let Some(item) = seat.and_then(network_pick_recall) {
        // Held to the rules and the build as they are now: a pin added since
        // may have taken the item, or the slot before it.
        if allowed(&item) {
            if let Some(index) = scan_idx_cached(ctx, item.as_bytes()) {
                if !spoken.contains(&index) {
                    return Some(index);
                }
            }
        }
    }

    let net = NETWORK_AGENT.load(Ordering::Relaxed) as usize;
    // Once per pick, not per candidate: `network_ready` is two `VirtualQuery`
    // calls, and a pick scores every final there is.
    if !itemnet_addr_valid() || !network_ready(net) {
        return None;
    }
    let champion = crate::build_config::champion_roster_index(champ)? as u64;
    let mut lineup = [NET_NO_CHAMPION; 11];
    lineup[lane] = champion;
    lineup[10] = lane as u64;
    let mut build: Vec<u64> = taken
        .iter()
        .copied()
        .filter(|&index| !buy_is_boots(ctx, index))
        .collect();
    build.push(0);
    let last = build.len() - 1;

    let forward: ItemNetFn = core::mem::transmute(exe_base_addr() + ITEMNET_FORWARD_RVA);
    let mut scored: Vec<(f32, u64, String)> = Vec::new();
    // From a start spread by champion, like every other walk of this list: a
    // network with nothing to say yet scores every build the same, and would
    // otherwise hand the whole league the first final in it.
    let candidates = auto_cands();
    let start = champ_spread(champ, candidates.len());
    for step in 0..candidates.len() {
        let Some(key) = item_id_to_key(candidates[(start + step) % candidates.len()]) else {
            continue;
        };
        if !allowed(&key) {
            continue;
        }
        let Some(index) = scan_idx_cached(ctx, key.as_bytes()) else {
            continue;
        };
        if spoken.contains(&index) {
            continue;
        }
        build[last] = index;
        let score = forward(
            net,
            lineup.as_ptr() as usize,
            build.as_ptr(),
            build.len() as u64,
            0,
        );
        if score.is_finite() {
            scored.push((score, index, key));
        }
    }
    // What the save's item balance patches have made of each item, as a share
    // of how far apart the network puts these candidates
    // ([`crate::patches::LEAN_SPREAD`]): a nudge between items it rates alike,
    // and nothing while it rates them all the same. Only among the candidates
    // the rules allowed above.
    let (low, high) = scored
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), (score, _, _)| {
            (low.min(*score), high.max(*score))
        });
    let spread = (high - low).max(0.0);
    // How this champion has done with each item, likewise
    // ([`crate::item_stats::win_rates`]); the seat memo above keeps a match's
    // two runs on one answer.
    let results = crate::item_stats::win_rates::current();
    let mut best: Option<(f32, u64, String)> = None;
    for (score, index, key) in scored {
        let score = score
            + crate::patches::leaning(&key) * crate::patches::LEAN_SPREAD * spread
            + crate::item_stats::win_rates::lean(results.as_deref(), champ, &key)
                * crate::item_stats::win_rates::LEAN_SPREAD
                * spread;
        // The first of equals wins, so a tie falls the same way every time.
        if best.as_ref().is_none_or(|(top, _, _)| score > *top) {
            best = Some((score, index, key));
        }
    }
    let (_, index, key) = best?;
    if let Some(seat) = seat {
        network_pick_remember(seat, key);
    }
    Some(index)
}

// Whether [`retier_unstarted`] has capped a build this session. Until it
// has, no build can hold a legendary target and nothing needs putting back,
// so a session that never leaves All Radiants runs none of this.
static TIERS_RULED: AtomicBool = AtomicBool::new(false);

// Item Rules (`crate::item_tiers`): rewrites every slot target from `from` on
// to the form `form` gives, where the catalog has it. `from` is never below the
// owned count: lowering the target of a slot already upgraded past it would
// leave the athlete buying nothing for the rest of the match.
unsafe fn retier_unstarted(
    ctx: usize,
    athlete: usize,
    from: u64,
    form: impl Fn(&str) -> Option<String>,
) {
    let (Some(ptr), Some(len)) = (
        safe_read_u64(athlete + O_ATHLETE_BUILD_PTR),
        safe_read_u64(athlete + O_ATHLETE_BUILD_LEN),
    ) else {
        return;
    };
    let (ptr, len) = (ptr as usize, len as usize);
    if ptr < 0x10000 || len > BUY_MEMO_BUILD_MAX || !readable(ptr, len * 8) {
        return;
    }
    for si in (from as usize)..len {
        let index = rd_u64(ptr + si * 8);
        let Some(wanted) = catalog_name_at(ctx, index).and_then(|key| form(&key)) else {
            continue;
        };
        let Some(other) = scan_idx_cached(ctx, wanted.as_bytes()) else {
            continue;
        };
        if other != index && writable(ptr + si * 8, 8) {
            wr_u64(ptr + si * 8, other);
        }
    }
}

// Item Rules, No Radiants: holds the slot in hand (`owned - 1`) at its
// legendary too, unless the item in hand is already the radiant or unreadable.
// A component or the legendary itself in hand is finished by the lower target.
unsafe fn cap_slot_in_hand(ctx: usize, athlete: usize, owned: u64) {
    let Some(slot) = owned.checked_sub(1) else {
        return;
    };
    let (Some(ptr), Some(len), Some(items), Some(items_len)) = (
        safe_read_u64(athlete + O_ATHLETE_BUILD_PTR),
        safe_read_u64(athlete + O_ATHLETE_BUILD_LEN),
        safe_read_u64(athlete + O_ATHLETE_ITEMS_PTR),
        safe_read_u64(athlete + O_ATHLETE_ITEMS_LEN),
    ) else {
        return;
    };
    if (ptr as usize) < 0x10000 || slot >= len || len as usize > BUY_MEMO_BUILD_MAX {
        return;
    }
    // After the bounds: `slot` is under the build's length here.
    let at = ptr as usize + slot as usize * 8;
    if !readable(at, 8) {
        return;
    }
    let index = rd_u64(at);
    let Some(target) = catalog_name_at(ctx, index) else {
        return;
    };
    let Some(legendary) = crate::item_tiers::legendary_of(&target) else {
        return;
    };
    match catalog_name_in(items as usize, items_len, slot) {
        Some(in_hand) if in_hand != target => {}
        _ => return,
    }
    let Some(other) = scan_idx_cached(ctx, legendary.as_bytes()) else {
        return;
    };
    if other != index && writable(at, 8) {
        wr_u64(at, other);
    }
}

// The catalog index of the radiant over the item at `index`, where that
// item is a legendary with one; `index` itself otherwise. For reading a
// slot Item Rules holds at its legendary the way the build was decided.
unsafe fn radiant_index(ctx: usize, index: u64) -> u64 {
    catalog_name_at(ctx, index)
        .and_then(|key| crate::item_tiers::radiant_of(&key))
        .and_then(|radiant| scan_idx_cached(ctx, radiant.as_bytes()))
        .unwrap_or(index)
}

// Smart Builds rules 6 and 9 over a build just grown to six, which the stable
// hook's pass never saw (`smart_builds::sort_by_timing`). Slots up to the one
// being built (`owned`), the player's pins and the boots stay put.
unsafe fn reorder_unbought(
    ctx: usize,
    champ: &str,
    slots: &mut [u64],
    owned: u64,
    designate: bool,
) {
    let movable: Vec<usize> = (owned as usize + 1..slots.len())
        .filter(|&j| !(designate && crate::build_config::pinned_key_raw(champ, j).is_some()))
        .filter(|&j| !buy_is_boots(ctx, slots[j]))
        .collect();
    let mut picks: Vec<u64> = movable.iter().map(|&j| slots[j]).collect();
    // The fit too, so a jungler's role item (rule 9) stays ahead of the early
    // items this sort pulls forward, and a support's World Atlas item ahead of
    // everything (`smart_builds::buy_order`).
    let fit = crate::smart_builds::fit(champ, crate::build_config::role_for_champion(champ));
    crate::smart_builds::sort_by_timing(&mut picks, fit, |&index| catalog_name_at(ctx, index));
    for (&j, index) in movable.iter().zip(picks) {
        slots[j] = index;
    }
}

// Grows the athlete's build `Vec` to `slots.len()`, writing every slot from
// `old_len` on, and returns its new length (`old_len` if anything declined).
// Reallocates only when `cap` is short, and writes ptr/cap at once, since a
// successful realloc may have freed the old block.
unsafe fn grow_build(athlete: usize, ptr: usize, cap: u64, old_len: u64, slots: &[u64]) -> u64 {
    let new_len = slots.len();
    let old = old_len as usize;
    if new_len <= old {
        return old_len;
    }
    let np = if cap as usize >= new_len {
        ptr
    } else {
        let realloc: ReallocFn = core::mem::transmute(exe_base_addr() + RVA_REALLOC);
        let np = realloc(ptr, cap as usize * 8, 8, new_len * 8);
        if np < 0x10000 {
            return old_len;
        }
        wr_u64(athlete + O_ATHLETE_BUILD_PTR, np as u64);
        wr_u64(athlete + O_ATHLETE_BUILD_CAP, new_len as u64);
        np
    };
    if !writable(np + old * 8, (new_len - old) * 8) {
        return old_len;
    }
    for (i, &value) in slots.iter().enumerate().skip(old) {
        wr_u64(np + i * 8, value);
    }
    wr_u64(athlete + O_ATHLETE_BUILD_LEN, new_len as u64);
    new_len as u64
}

// Whether the buy detour grows builds past the game's four slots, so a 5th and
// 6th exist for Smart Builds' boots to wait for
// (`build_config::later_slot_open`). `grow`'s conditions in `buy_replace_ctx`,
// less the per-athlete ones, plus the detour being in.
pub(crate) fn builds_grow_past_four() -> bool {
    BUILD_EXTEND_ENABLED
        && BUY_PROBE_INSTALLED.load(Ordering::Relaxed) == 1
        && crate::build_config::picker_slots() > crate::build_config::game_slots()
        && realloc_ok()
}

// Whether this athlete's build `Vec` still has to grow to
// `build_config::picker_slots()`. On the buy hot path ahead of the background
// early exit, so it reads VEH-guarded; it mirrors `grow` in `buy_replace_ctx`,
// and the two must change together.
unsafe fn needs_build_extension(athlete: usize) -> bool {
    // `realloc_ok` too: an athlete whose Vec can never grow must not keep
    // taking the slow path on every buy. It is one cached atomic load.
    if !BUILD_EXTEND_ENABLED || !realloc_ok() {
        return false;
    }
    let target = crate::build_config::picker_slots() as u64;
    match (
        safe_read_u64(athlete + O_ATHLETE_BUILD_CAP),
        safe_read_u64(athlete + O_ATHLETE_BUILD_LEN),
    ) {
        (Some(cap), Some(len)) => len >= 3 && len < target && cap >= len,
        _ => false,
    }
}

// Fixed words at the front of [`BuyInputs`]; the build targets follow.
const BUY_INPUT_FIXED: usize = 13;
// Longest build [`BuyInputs`] holds. The detour grows builds to
// `build_config::picker_slots()` (6); a longer one is never memoized.
const BUY_MEMO_BUILD_MAX: usize = 8;

// Everything `buy_replace_ctx` decides an athlete's build from, read without
// a syscall. Two calls with equal inputs make the same decision.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BuyInputs([u64; BUY_INPUT_FIXED + BUY_MEMO_BUILD_MAX]);

// Reads [`BuyInputs`] for `athlete`; `None` when any of it is unreadable or the
// build is too long, and the call takes the full path. Covers everything the
// full path decides from (not gold), the network's pick through its inputs.
unsafe fn buy_inputs(
    athlete: usize,
    rsp_entry: usize,
    seed: u64,
    is_live: bool,
) -> Option<BuyInputs> {
    let read = |offset: usize| safe_read_u64(athlete + offset);
    let ptr = read(O_ATHLETE_BUILD_PTR)?;
    let len = read(O_ATHLETE_BUILD_LEN)?;
    if len as usize > BUY_MEMO_BUILD_MAX {
        return None;
    }
    // Whose builds the athlete takes; which other player's is in the pins'
    // generation, which their builds coming in bumps.
    let mine = match pin_owner(athlete) {
        None => 0,
        Some(crate::build_config::PinOwner::Own) => 1,
        Some(crate::build_config::PinOwner::Player(_)) => 2,
    };
    let flags = is_live as u64
        | (COMPTEST_MATCH.load(Ordering::Relaxed) as u64) << 1
        | (crate::build_config::is_test_match(seed) as u64) << 2
        | mine << 3
        | (crate::build_config::own_team_only_enabled() as u64) << 5
        | (crate::build_config::smart_boots_enabled() as u64) << 6
        | (crate::item_tiers::rule().code() as u64) << 7;
    let fixed: [u64; BUY_INPUT_FIXED] = [
        seed,
        read(O_ATHLETE_ID)?,
        read(O_ATHLETE_CHAMP_PTR)?,
        read(O_ATHLETE_CHAMP_LEN)?,
        read(O_ATHLETE_TEAM)?,
        read(O_ATHLETE_POS)? & 0xffff_ffff,
        read(O_ATHLETE_ITEMS_LEN)?, // owned
        read(O_ATHLETE_BUILD_CAP)?, // build cap
        ptr,
        len,
        safe_read_u64(rsp_entry + BUY_ENTRY_CTX)?, // ctx: the catalog every pick resolves in
        flags,
        crate::build_config::pins_generation(),
    ];
    let mut words = [0u64; BUY_INPUT_FIXED + BUY_MEMO_BUILD_MAX];
    words[..BUY_INPUT_FIXED].copy_from_slice(&fixed);
    for i in 0..len as usize {
        words[BUY_INPUT_FIXED + i] = safe_read_u64(ptr as usize + i * 8)?;
    }
    Some(BuyInputs(words))
}

// Athletes remembered per thread: a worker steps several fixtures in turn, and
// a miss only costs the full path.
const BUY_MEMO_SLOTS: usize = 64;

// Which athlete a [`BuyInputs`] belongs to: match seed, athlete id and build
// `Vec` address. Not the athlete pointer, which the game reuses for every
// athlete of a team.
fn buy_memo_key(inputs: &BuyInputs) -> [u64; 3] {
    [inputs.0[0], inputs.0[1], inputs.0[8]]
}

// Per athlete, the inputs of its last buy decision that changed nothing.
struct BuyMemo {
    entries: [([u64; 3], BuyInputs); BUY_MEMO_SLOTS],
    next: usize,
}

thread_local! {
    // `const` and no `Drop`: no lazy init or destructor registration on the
    // detour's threads, as with `SEH_T`.
    static BUY_MEMO: core::cell::RefCell<BuyMemo> = const {
        core::cell::RefCell::new(BuyMemo {
            entries: [([0; 3], BuyInputs([0; BUY_INPUT_FIXED + BUY_MEMO_BUILD_MAX])); BUY_MEMO_SLOTS],
            next: 0,
        })
    };
}

// Whether this athlete's last decision on this thread changed nothing and was
// made from exactly `inputs` -- so this one would change nothing either.
fn buy_memo_hit(inputs: &BuyInputs) -> bool {
    let key = buy_memo_key(inputs);
    BUY_MEMO
        .try_with(|memo| {
            memo.try_borrow().is_ok_and(|memo| {
                memo.entries
                    .iter()
                    .any(|(known_key, known)| *known_key == key && known == inputs)
            })
        })
        .unwrap_or(false)
}

// Remembers that a decision from `inputs` changed nothing for `athlete`,
// replacing whatever this thread held for it.
fn buy_memo_store(inputs: BuyInputs) {
    crate::perf::count(crate::perf::Section::BuyMemoStored);
    let key = buy_memo_key(&inputs);
    let _ = BUY_MEMO.try_with(|memo| {
        let Ok(mut memo) = memo.try_borrow_mut() else {
            return;
        };
        let known = memo
            .entries
            .iter()
            .position(|(known_key, _)| *known_key == key);
        let slot = known.unwrap_or(memo.next);
        if known.is_none() {
            memo.next = (slot + 1) % BUY_MEMO_SLOTS;
        }
        memo.entries[slot] = (key, inputs);
    });
}

// -- Control's shop picks -----------------------------------------------
//
// Control (`tft2_pov`) lets the player take over a champion with a shop that
// writes into the athlete's build `Vec`, and Control's pick beats a pin (user,
// 2026-10-13). A pick is a slot holding something other than what this detour
// left at its last full pass, remembered per sim copy under the buy memo's key;
// none of this runs unless Control is enabled.
const CONTROL_MOD_ID: &str = "tft2_pov";

// Whether Control is enabled this session, read once like the game's own list;
// unreadable means no.
fn control_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| {
                exe.parent()
                    .map(|game| game.join(crate::item_stats::toolbox_tab::MODS_JSON))
            })
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|document| {
                crate::item_stats::toolbox_tab::listed_enabled(&document, CONTROL_MOD_ID)
            })
            .unwrap_or(false)
    })
}

// One athlete's build as the last full pass left it, and the slots picked
// through Control since, a bit a slot.
struct LeftBuild {
    slots: Vec<u64>,
    picked: u64,
}

// Builds remembered at most, oldest dropped first. Under `own_team_only` only
// the player's athletes are tracked; with it off, every athlete a pin can
// reach is, a league day's worth of them.
const LEFT_BUILDS_KEPT: usize = 512;

struct LeftBuilds {
    by_key: HashMap<[u64; 3], LeftBuild>,
    order: std::collections::VecDeque<[u64; 3]>,
}

static LEFT_BUILDS: Mutex<Option<LeftBuilds>> = Mutex::new(None);

// An athlete's build `Vec` and its targets, read without a syscall.
unsafe fn read_build(athlete: usize) -> Option<(u64, Vec<u64>)> {
    let ptr = safe_read_u64(athlete + O_ATHLETE_BUILD_PTR)?;
    let len = safe_read_u64(athlete + O_ATHLETE_BUILD_LEN)?;
    if ptr < 0x10000 || len > 16 {
        return None;
    }
    let slots = (0..len as usize)
        .map(|j| safe_read_u64(ptr as usize + j * 8))
        .collect::<Option<Vec<u64>>>()?;
    Some((ptr, slots))
}

// The slots of `build` picked through Control: those found before, and any
// holding something else than the last full pass left there. An athlete
// that owns nothing yet is at the start of a sim copy, with nothing picked.
fn control_picks(key: [u64; 3], owned: u64, build: &[u64]) -> u64 {
    if owned == 0 {
        return 0;
    }
    let Ok(guard) = LEFT_BUILDS.lock() else {
        return 0;
    };
    let Some(left) = guard.as_ref().and_then(|builds| builds.by_key.get(&key)) else {
        return 0;
    };
    build
        .iter()
        .zip(&left.slots)
        .enumerate()
        .filter(|(_, (now, was))| now != was)
        .fold(left.picked, |picked, (slot, _)| picked | (1 << slot))
}

// Remembers what a full pass left in a build, with the picks found in it.
fn note_left_build(key: [u64; 3], slots: Vec<u64>, picked: u64) {
    let Ok(mut guard) = LEFT_BUILDS.lock() else {
        return;
    };
    let builds = guard.get_or_insert_with(|| LeftBuilds {
        by_key: HashMap::new(),
        order: std::collections::VecDeque::new(),
    });
    if builds
        .by_key
        .insert(key, LeftBuild { slots, picked })
        .is_none()
    {
        builds.order.push_back(key);
        while builds.order.len() > LEFT_BUILDS_KEPT {
            if let Some(old) = builds.order.pop_front() {
                builds.by_key.remove(&old);
            }
        }
    }
}

unsafe extern "C" fn buy_replace_ctx(saved: *mut u64, rsp_entry: usize) -> u64 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> u64 {
        // Relabelled as the call gets further, so each exit is timed as the
        // kind of call it was: an early exit, a memo hit, or a full pass.
        let mut probe = crate::perf::Probe::sim(crate::perf::Section::BuyEarlyExit);
        if saved.is_null() {
            return 0;
        }
        let athlete = *saved.add(BUY_SAVED_ATHLETE) as usize;
        if athlete < 0x10000 {
            return 0;
        }
        // Spectate check first, from three memory reads: the provider, and
        // its seed matching `LIVE_SEED` (or the provider being
        // `RENDER_PROVIDER`) marks the on-screen match. Most buy calls are
        // background sims and must exit before any syscall.
        let lseed = LIVE_SEED.load(Ordering::Relaxed);
        let provider_now = safe_read_u64(rsp_entry + BUY_ENTRY_PROVIDER).unwrap_or(0);
        let seed_r9 = if provider_now >= 0x10000 && provider_now < 0x0000_8000_0000_0000 {
            safe_read_u64(provider_now as usize + O_PROVIDER_SEED).unwrap_or(0)
        } else {
            0
        };
        let seed_match_r9 = lseed != 0 && seed_r9 == lseed;
        let rp = RENDER_PROVIDER.load(Ordering::Relaxed);
        let is_live = seed_match_r9 || (rp != 0 && provider_now != 0 && provider_now == rp);
        // Rule 18's route picker is not handed the match, so every buy notes
        // it for the athlete (`route_fixup`), and whether the editor's rows
        // reach the athlete for their component focus: everyone's under "Apply
        // To All Players", else the player's (a test's both sides; in
        // multiplayer each player's), as with `is_player` below. Asked only
        // while some row has a focus.
        if ROUTE_CHOICE {
            let reached = crate::build_config::any_focus()
                && (!crate::build_config::own_team_only_enabled()
                    || (COMPTEST_MATCH.load(Ordering::Relaxed) && is_live)
                    || crate::build_config::is_test_match(seed_r9)
                    || pin_owner(athlete).is_some());
            crate::route_choice::note_seat(athlete, seed_r9, reached);
        }
        // Background buys exit here unless the athlete is a player's (mine, or
        // in multiplayer another player's), a test's, or still needs its build
        // grown (`needs_build_extension`: two VEH reads, true at most once per
        // athlete). The same decision runs in background and on-screen copies
        // of a match, so they converge.
        if !is_live
            && !crate::build_config::is_test_match(seed_r9)
            && pin_owner(athlete).is_none()
            && !needs_build_extension(athlete)
        {
            return 0;
        }
        // Per-athlete memo: `run_tick` calls this every tick for every dead or
        // in-fountain athlete, and everything below is a function of
        // [`BuyInputs`]. A call whose inputs match the last call that changed
        // nothing passes through.
        probe.set(crate::perf::Section::BuyMemoHit);
        let memo_inputs = buy_inputs(athlete, rsp_entry, seed_r9, is_live);
        if memo_inputs.is_none() {
            crate::perf::count(crate::perf::Section::BuyUnmemoizable);
        }
        if memo_inputs.is_some_and(|inputs| buy_memo_hit(&inputs)) {
            return 0;
        }
        probe.set(crate::perf::Section::BuyFullPass);
        // Only on-screen buys and background buys by my athletes get here. The
        // build len is read only as proof that the raw reads below are in
        // bounds.
        let (Some(owned), Some(cptr), Some(clen), Some(_)) = (
            safe_read_u64(athlete + O_ATHLETE_ITEMS_LEN), // owned
            safe_read_u64(athlete + O_ATHLETE_CHAMP_PTR),
            safe_read_u64(athlete + O_ATHLETE_CHAMP_LEN),
            safe_read_u64(athlete + O_ATHLETE_BUILD_LEN),
        ) else {
            return 0;
        };
        let (cptr, clen) = (cptr as usize, clen as usize);
        let mut champ_bytes = Vec::new();
        if cptr < 0x10000
            || clen == 0
            || clen > 48
            || !safe_read_bytes(cptr, clen, &mut champ_bytes)
        {
            return 0;
        }
        let champ_cow = String::from_utf8_lossy(&champ_bytes);
        let champ: &str = champ_cow.as_ref();
        // Before any pin is looked up: the lane every lookup below resolves in,
        // and whose builds they read (in multiplayer, another player's athlete
        // takes that player's).
        crate::build_config::set_athlete_lane(athlete_lane(athlete));
        let (owner, _owner_scope) = take_pin_owner(athlete);
        // Both sides of a comp test are the player's, so it bypasses the team
        // gate, but only on screen: `COMPTEST_MATCH` is sticky, and background
        // sims after a comp test would otherwise give every athlete the
        // player's pins.
        let is_comptest_live = COMPTEST_MATCH.load(Ordering::Relaxed) && is_live;
        // Lane and 5v5 tests, by the route call's `mode` (the comp-test
        // retaddrs date from 0.5.3), and only the test's own match, since
        // league fixtures simulate alongside it
        // (`build_config::note_test_spawn`).
        let is_training = crate::build_config::is_test_match(seed_r9);
        let is_player = if is_comptest_live || is_training {
            true // a test: both sides are the player's
        } else {
            owner.is_some()
        };
        if crate::own_team_log::ENABLED && crate::build_config::has_pins(champ) {
            let ctx = rd_u64(rsp_entry + BUY_ENTRY_CTX) as usize;
            let bptr = rd_u64(athlete + O_ATHLETE_BUILD_PTR) as usize;
            let blen = rd_u64(athlete + O_ATHLETE_BUILD_LEN);
            let build: Vec<Option<String>> = if ctx >= 0x10000
                && bptr >= 0x10000
                && blen <= 8
                && readable(bptr, blen as usize * 8)
            {
                (0..blen as usize)
                    .map(|j| catalog_name_at(ctx, rd_u64(bptr + j * 8)))
                    .collect()
            } else {
                Vec::new()
            };
            let aid = safe_read_u64(athlete + O_ATHLETE_ID);
            crate::own_team_log::on_change(
                &format!("buy {champ} aid={aid:?} provider=0x{provider_now:x}"),
                format!(
                    "owned={} is_player={} mine={:?} owner={:?} training={} live={} provider=0x{:x} seed=0x{:x} build={:?}",
                    owned,
                    is_player,
                    is_my_athlete(athlete),
                    owner,
                    is_training,
                    is_live,
                    provider_now,
                    seed_r9,
                    build
                ),
            );
        }
        // Item Rules (`crate::item_tiers`): everything below decides on radiant
        // targets, so slots an earlier pass held at legendary are put back
        // first and capped again after the growth. Only unstarted slots
        // ([`retier_unstarted`]); a started one is read as its radiant where
        // the build is copied out.
        let tiers_rule = crate::item_tiers::rule();
        let tiers_ctx = rd_u64(rsp_entry + BUY_ENTRY_CTX) as usize;
        let tiers_put_back = tiers_rule != crate::item_tiers::Rule::AllRadiants
            || TIERS_RULED.load(Ordering::Relaxed);
        // The editor's scope toggle, read once for the four slots below and the
        // 5th and 6th.
        let own_team_only = crate::build_config::own_team_only_enabled();
        // The slots picked through Control's shop, which no pin takes back
        // ([`control_picks`]); tracked for the athletes the pins reach.
        let aid = safe_read_u64(athlete + O_ATHLETE_ID).unwrap_or(0);
        let track = (is_player || !own_team_only) && control_enabled();
        let picked = if track {
            read_build(athlete).map_or(0, |(ptr, build)| {
                control_picks([seed_r9, aid, ptr], owned, &build)
            })
        } else {
            0
        };
        // Item Rules' put-back, after Control's check: that compares the build
        // as this pass found it with what the last one left, capped slots and
        // all, and this is the pass's first write.
        if tiers_put_back {
            retier_unstarted(tiers_ctx, athlete, owned, crate::item_tiers::radiant_of);
        }
        // The game's four slots under `own_team_only`: the player's pins
        // written straight into the build `Vec`, gated on `is_player`. The
        // stable hook (`item_build_hook::decide_build`) sets these slots
        // otherwise but cannot tell sides apart, so exactly one of the two
        // runs.
        //
        // Slot 0 is already bought by the first buy decision, which is why
        // `cap_spawn` (`SPAWN_INJECT_ENABLED`) plants it at spawn.
        if own_team_only && is_player {
            let ctx012 = rd_u64(rsp_entry + BUY_ENTRY_CTX) as usize;
            let bptr = rd_u64(athlete + O_ATHLETE_BUILD_PTR) as usize;
            let blen = rd_u64(athlete + O_ATHLETE_BUILD_LEN);
            if ctx012 >= 0x10000
                && bptr >= 0x10000
                && blen >= 1
                && blen <= 8
                && readable(bptr, (blen as usize) * 8)
            {
                for si in 0..crate::build_config::game_slots() as u8 {
                    if (si as u64) >= blen {
                        break;
                    } // build has no such slot
                    if owned > si as u64 {
                        continue;
                    } // slot already purchased -> too late
                    if picked & (1 << si) != 0 {
                        continue;
                    } // picked through Control -> the player's choice stands
                    let idx = slot_n_catalog_index(champ, si, |key| scan_idx_cached(ctx012, key));
                    if let Some(t) = idx {
                        // Skip a write of the value already there, which most
                        // writes were.
                        if rd_u64(bptr + (si as usize) * 8) == t {
                            continue;
                        }
                        // Never plant a second copy of an item the build
                        // already targets (the engine chose unpinned slots
                        // blind to the pins). An earlier copy is bought or
                        // being built, so this slot keeps the engine's item; a
                        // later one swaps. Boots clash with any pair, and a
                        // slot pinned to what it holds is a deliberate
                        // duplicate.
                        let pin_at = |j: usize| {
                            slot_n_catalog_index(champ, j as u8, |key| scan_idx_cached(ctx012, key))
                        };
                        let pin_boots = buy_is_boots(ctx012, t);
                        let elsewhere =
                            (0..blen as usize).filter(|&j| j != si as usize).find(|&j| {
                                let there = rd_u64(bptr + j * 8);
                                (there == t || (pin_boots && buy_is_boots(ctx012, there)))
                                    && pin_at(j) != Some(there)
                            });
                        if let Some(j) = elsewhere {
                            // A later slot picked through Control holding the
                            // pinned item honours the pin too, by the player's
                            // hand, and is not moved.
                            if j < si as usize || picked & (1 << j) != 0 {
                                continue;
                            }
                            if writable(bptr, (blen as usize) * 8) {
                                wr_u64(bptr + j * 8, rd_u64(bptr + (si as usize) * 8));
                                wr_u64(bptr + (si as usize) * 8, t);
                            }
                            continue;
                        }
                        // The pin covers Smart Builds' boots (rule 7): move
                        // them as `cap_spawn` does (`displaced_boots_slot`)
                        // unless the player pinned a pair. Later slots are
                        // unbought; the first only while nothing is.
                        let here = rd_u64(bptr + (si as usize) * 8);
                        if !pin_boots
                            && buy_is_boots(ctx012, here)
                            && !(0..crate::build_config::picker_slots())
                                .any(|j| pin_at(j).is_some_and(|pin| buy_is_boots(ctx012, pin)))
                        {
                            let free =
                                displaced_boots_slot(champ, si as usize, blen as usize, owned == 0)
                                    .filter(|&j| picked & (1 << j) == 0);
                            if let Some(j) = free {
                                if writable(bptr + j * 8, 8) {
                                    wr_u64(bptr + j * 8, here);
                                }
                            }
                        }
                        if writable(bptr + (si as usize) * 8, 8) {
                            wr_u64(bptr + (si as usize) * 8, t);
                        }
                    }
                }
            }
        }
        // How long this athlete's build should end up: the game's four, and
        // the 5th and 6th this half adds.
        let target = crate::build_config::picker_slots() as u64;
        if target < 4 {
            return 0;
        }
        if !SHADOW_CALL_NAMES {
            return 0;
        }
        // The slots the engine never plans: `in_place` rewrites a changed pin
        // where it stands, and `grow` extends a short `Vec` (to the mod's six,
        // or a 3-long build's 4th) and fills every new slot before `len` moves.
        // `grow` is the only path to `RVA_REALLOC`, behind `realloc_ok`; keep
        // it in step with `needs_build_extension`.
        let mut build_len = rd_u64(athlete + O_ATHLETE_BUILD_LEN);
        let cap_now = rd_u64(athlete + O_ATHLETE_BUILD_CAP);
        let in_place = build_len >= 4 && cap_now >= 4;
        let grow = BUILD_EXTEND_ENABLED
            && build_len >= 3
            && build_len < target
            && cap_now >= build_len
            && realloc_ok();
        if in_place || grow {
            let ptr = rd_u64(athlete + O_ATHLETE_BUILD_PTR) as usize;
            // Every live slot is read below, and in place writes build[4..].
            let live = build_len.min(16) as usize;
            let ok = ptr >= 0x10000
                && readable(ptr, live * 8)
                && writable(athlete + O_ATHLETE_BUILD_CAP, 0x18)
                && (!in_place || writable(ptr, live * 8));
            if ok {
                let ctx = rd_u64(rsp_entry + BUY_ENTRY_CTX) as usize;
                // The pins' team gate: with `own_team_only` off a pin applies
                // to whoever plays the champion, on both teams; with it on,
                // only my athletes get theirs.
                let designate = !own_team_only || is_player;
                // The whole build as it will stand. A started slot Item Rules
                // holds at legendary is read as its radiant, so later pins and
                // picks still see it.
                let mut slots: Vec<u64> = (0..live)
                    .map(|i| {
                        let index = rd_u64(ptr + i * 8);
                        if tiers_put_back && (i as u64) < owned {
                            radiant_index(ctx, index)
                        } else {
                            index
                        }
                    })
                    .collect();
                // Grown slots 5 and 6 take only a changed pin, while unbought;
                // their automatic picks stand.
                if designate {
                    for si in 4..slots.len().min(target as usize) {
                        if owned > si as u64 || picked & (1 << si) != 0 {
                            continue;
                        }
                        let Some(t) = pinned_extra_slot(ctx, champ, si, &slots[..si]) else {
                            continue;
                        };
                        if slots[si] != t && writable(ptr + si * 8, 8) {
                            wr_u64(ptr + si * 8, t);
                            slots[si] = t;
                        }
                    }
                }
                if grow {
                    // Each new slot's item and how it was come by, for the
                    // Check Tactics panel's test log.
                    let mut picks: Vec<(u64, &'static str)> = Vec::new();
                    while (slots.len() as u64) < target {
                        let si = slots.len();
                        let buyer = Buyer {
                            athlete,
                            seed: seed_r9,
                        };
                        match extra_slot_pick(ctx, buyer, champ, si, &slots, designate) {
                            Some(t) => {
                                picks.push((t, PICKED_BY.with(|picked| picked.get())));
                                slots.push(t);
                            }
                            None => break,
                        }
                    }
                    if slots.len() as u64 > build_len {
                        let old_len = build_len as usize;
                        // Not over a Control pick, which stays where it was put.
                        if picked == 0 {
                            reorder_unbought(ctx, champ, &mut slots, owned, designate);
                        }
                        build_len = grow_build(athlete, ptr, cap_now, build_len, &slots);
                        if crate::own_team_log::ENABLED && crate::build_config::has_pins(champ) {
                            crate::own_team_log::line(|| {
                                format!(
                                    "grown: {} aid={:?} owned={} designate={} build={:?}",
                                    champ,
                                    safe_read_u64(athlete + O_ATHLETE_ID),
                                    owned,
                                    designate,
                                    slots
                                        .iter()
                                        .take(build_len as usize)
                                        .map(|&index| catalog_name_at(ctx, index))
                                        .collect::<Vec<_>>()
                                )
                            });
                        }
                        // `grow_build` writes only the new slots, and rule 6
                        // may have moved old ones: write those back once the
                        // growth held (the `Vec` may have moved).
                        let new_ptr = rd_u64(athlete + O_ATHLETE_BUILD_PTR) as usize;
                        if build_len as usize == slots.len()
                            && new_ptr >= 0x10000
                            && writable(new_ptr, old_len * 8)
                        {
                            for (j, &index) in slots.iter().enumerate().take(old_len) {
                                // Rule 6 moves nothing at or before the slot
                                // in hand, and a started slot's target is
                                // not this copy's to restore (Item Rules).
                                if (j as u64) < owned {
                                    continue;
                                }
                                if rd_u64(new_ptr + j * 8) != index {
                                    wr_u64(new_ptr + j * 8, index);
                                }
                            }
                        }
                        // For the Check Tactics panel: the whole grown build,
                        // once per athlete, in the order rule 6 left it.
                        if build_len as usize == slots.len() {
                            let keys = slots
                                .iter()
                                .map(|&index| catalog_name_at(ctx, index))
                                .collect::<Option<Vec<String>>>();
                            let lane = safe_read_u64(athlete + O_ATHLETE_POS)
                                .map(|pos| (pos & 0xffff_ffff) as usize);
                            let side = safe_read_u64(athlete + O_ATHLETE_TEAM);
                            let picks = picks
                                .iter()
                                .filter_map(|&(index, how)| {
                                    Some((catalog_name_at(ctx, index)?, how))
                                })
                                .collect();
                            if let (Some(keys), Some(lane), Some(side)) = (keys, lane, side) {
                                crate::match_builds::note_grown(
                                    seed_r9,
                                    side,
                                    lane,
                                    safe_read_u64(athlete + O_ATHLETE_ID),
                                    champ,
                                    keys,
                                    picks,
                                    designate,
                                );
                            }
                        }
                    }
                }
            }
        }
        // Item Rules, the other half: First Item Radiant caps every unstarted
        // slot after the first, No Radiants every unstarted slot plus the one
        // in hand while safe (`cap_slot_in_hand`). A pass that only put back
        // and capped again is remembered like one that wrote nothing.
        match tiers_rule {
            crate::item_tiers::Rule::AllRadiants => {}
            crate::item_tiers::Rule::FirstItemRadiant => {
                TIERS_RULED.store(true, Ordering::Relaxed);
                retier_unstarted(
                    tiers_ctx,
                    athlete,
                    owned.max(1),
                    crate::item_tiers::legendary_of,
                );
            }
            crate::item_tiers::Rule::NoRadiants => {
                TIERS_RULED.store(true, Ordering::Relaxed);
                retier_unstarted(tiers_ctx, athlete, owned, crate::item_tiers::legendary_of);
                cap_slot_in_hand(tiers_ctx, athlete, owned);
            }
        }

        // What this pass left, for the next one to tell Control's picks by.
        // After growth, under the `Vec` it grew into.
        if track {
            if let Some((ptr, build)) = read_build(athlete) {
                note_left_build([seed_r9, aid, ptr], build, picked);
            }
        }
        // The memo's other half: inputs unchanged by the whole pass mean it
        // wrote nothing, so they are remembered; a pass that wrote runs in full
        // again next call.
        if let Some(inputs) = memo_inputs {
            if buy_inputs(athlete, rsp_entry, seed_r9, is_live) == Some(inputs) {
                buy_memo_store(inputs);
            }
        }
        // Only build targets are planted here; nothing is bought on the
        // engine's behalf, so the original always runs.
        0
    }));
    r.unwrap_or(0)
}

// Installs the buy_item detour. The stub does `mov r10,rsp; push rax r11 r10 r9
// r8 rdx rcx` and calls `cap_fn(rcx = saved, rdx = rsp_entry)`.
unsafe fn install_replace_buy(
    rva: usize,
    orig_len: usize,
    cap_fn: usize,
) -> Result<usize, &'static str> {
    let mbase = exe_base_addr();
    if mbase == 0 {
        return Err("module 0");
    }
    let fn_addr = mbase + rva;
    if !readable(fn_addr, orig_len + 4) {
        return Err("fn unreadable");
    }
    const MEM_CR: u32 = 0x1000 | 0x2000;
    const RWX: u32 = 0x40;
    let stub = VirtualAlloc(0, 256, MEM_CR, RWX);
    if stub == 0 {
        return Err("VirtualAlloc");
    }
    let ret_addr = fn_addr + orig_len;
    let mut s: Vec<u8> = Vec::new();
    s.extend_from_slice(&[0x49, 0x89, 0xe2]);
    s.extend_from_slice(&[
        0x50, 0x41, 0x53, 0x41, 0x52, 0x41, 0x51, 0x41, 0x50, 0x52, 0x51,
    ]);
    s.extend_from_slice(&[0x48, 0x89, 0xe1]);
    s.extend_from_slice(&[0x4c, 0x89, 0xd2]);
    s.extend_from_slice(&[0x48, 0x83, 0xec, 0x20]);
    s.extend_from_slice(&[0x48, 0xb8]);
    s.extend_from_slice(&cap_fn.to_le_bytes());
    s.extend_from_slice(&[0xff, 0xd0]);
    s.extend_from_slice(&[0x48, 0x83, 0xc4, 0x20]);
    s.extend_from_slice(&[0x48, 0x85, 0xc0]);
    s.extend_from_slice(&[0x74, 0x0c]);
    s.extend_from_slice(&[
        0x59, 0x5a, 0x41, 0x58, 0x41, 0x59, 0x41, 0x5a, 0x41, 0x5b, 0x58, 0xc3,
    ]); // HANDLED: pop..ret
    s.extend_from_slice(&[
        0x59, 0x5a, 0x41, 0x58, 0x41, 0x59, 0x41, 0x5a, 0x41, 0x5b, 0x58,
    ]); // PASSTHROUGH: pop
    let mut orig = vec![0u8; orig_len];
    core::ptr::copy_nonoverlapping(fn_addr as *const u8, orig.as_mut_ptr(), orig_len);
    s.extend_from_slice(&orig);
    s.extend_from_slice(&[0xff, 0x25, 0x00, 0x00, 0x00, 0x00]);
    s.extend_from_slice(&ret_addr.to_le_bytes());
    core::ptr::copy_nonoverlapping(s.as_ptr(), stub as *mut u8, s.len());
    let mut patch = vec![0x90u8; orig_len];
    patch[0] = 0x48;
    patch[1] = 0xb8;
    patch[2..10].copy_from_slice(&stub.to_le_bytes());
    patch[10] = 0xff;
    patch[11] = 0xe0;
    let mut old: u32 = 0;
    if VirtualProtect(fn_addr, orig_len, RWX, &mut old) == 0 {
        return Err("VirtualProtect");
    }
    core::ptr::copy_nonoverlapping(patch.as_ptr(), fn_addr as *mut u8, orig_len);
    VirtualProtect(fn_addr, orig_len, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), fn_addr, orig_len);
    Ok(stub)
}
// Whether a non-zero team id has been seen; after that, 0 reports are ignored
// (one save alternated between 105 and 0).
static PID_NONZERO_SEEN: AtomicU64 = AtomicU64::new(0);
static PID_ZERO_CLEAN: AtomicU64 = AtomicU64::new(0); // 0 reports seen outside tests; 600 trusts a real team 0
const DIAG_BUY_OFF: bool = false; // master switch for buy injection (true = injection/identification OFF)
fn install_replace_4th() {
    if DIAG_BUY_OFF {
        return;
    }
    if BUY_PROBE_INSTALLED.load(Ordering::Relaxed) != 0 {
        return;
    }
    let base = unsafe { GetModuleHandleW(core::ptr::null()) } as usize;
    if base == 0 {
        return;
    }
    let fn_addr = base + RVA_BUY_ITEM;
    let ok = unsafe { readable(fn_addr, BUY_PROLOGUE.len()) }
        && (0..BUY_PROLOGUE.len()).all(|i| unsafe { *((fn_addr + i) as *const u8) } == BUY_PROLOGUE[i]);
    if !ok {
        // State 2 = signature moved (re-derive RVA_BUY_ITEM/BUY_PROLOGUE);
        // state 3 below = signature matched but the trampoline install failed.
        BUY_PROBE_INSTALLED.store(2, Ordering::Relaxed);
        return;
    }
    // The whole prologue: 16 bytes on 0.7.2 (the 8 pushes and `sub rsp`), 15
    // on 0.7.1 (7 pushes and `sub rsp`), 12 on 0.6.3..0.7.0 (the 8 pushes), 19
    // through 0.6.2. The stub reads the
    // arguments off the entry `rsp`, so the push count does not matter.
    match unsafe {
        install_replace_buy(RVA_BUY_ITEM, BUY_PROLOGUE.len(), buy_replace_ctx as *const () as usize)
    } {
        Ok(_) => BUY_PROBE_INSTALLED.store(1, Ordering::Relaxed),
        Err(_) => BUY_PROBE_INSTALLED.store(3, Ordering::Relaxed),
    }
}

// ===========================================================================
//  5th and 6th item slots
// ===========================================================================
//
// The game stops at four in four places, each byte-patched: the resolver's
// final gate (`patch_final_gate`), the tick's finals cap
// (`patch_tick_finals_cap`), and the in-match and result item rows
// (`patch_row_floor`, `patch_result_row_floor`). The build `Vec` is grown by
// `buy_replace_ctx` instead (`grow_build`).
//
// Every write address is derived from a signature unique in .text, never
// pinned separately: a mismatch skips the patch (in `4items_patches.txt`
// with `TRACE_FILES` on) and the engine stops at four as before.
const EXTRA_SLOT_PATCHES: bool = true;

// Checks `expect` at `sig`, then writes `writes`, both as (offset, byte).
// Already-patched bytes count as a match, so a second init is a no-op.
unsafe fn patch_bytes(
    name: &str,
    sig: usize,
    expect: &[(usize, u8)],
    writes: &[(usize, u8)],
) -> String {
    let span = expect
        .iter()
        .chain(writes)
        .map(|&(off, _)| off + 1)
        .max()
        .unwrap_or(0);
    if !readable(sig, span) {
        return format!("{name}: unreadable");
    }
    for &(off, want) in expect {
        let got = *((sig + off) as *const u8);
        let already = writes.iter().any(|&(w, value)| w == off && value == got);
        if got != want && !already {
            return format!("{name}: sig mismatch @+{off} = {got:#04x} (want {want:#04x})");
        }
    }
    const RWX: u32 = 0x40;
    for &(off, value) in writes {
        let at = sig + off;
        let mut old = 0u32;
        if VirtualProtect(at, 1, RWX, &mut old) == 0 {
            return format!("{name}: VirtualProtect fail @+{off}");
        }
        *(at as *mut u8) = value;
        VirtualProtect(at, 1, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at, 1);
    }
    format!("{name}: patched")
}

// The resolver's "four finals complete" gate (buy_item's second callee): `cmp
// rax,3 / jbe <price check>`, so a 5th final is never started, and `jbe` ->
// `jmp` treats four and up like three. On the 0.7.0 betas, as on 0.6.3, the
// count is in rbx (0.6.4 made it a call); re-find it by `cmp rbx,3 / jbe` ahead
// of the `[vt+0x70]` test.
unsafe fn patch_final_gate() -> String {
    let sig = exe_base_addr() + 0xf5eeba; // 0.8.0: resolver 0xf5ebf0 +0x2ca (0.8.0-beta: 0x103b4da, 0.7.4: 0x107c9fa)
    const EXPECT: [(usize, u8); 11] = [
        (0, 0x48),
        (1, 0x83),
        (2, 0xfb),
        (3, 0x03), //  cmp rbx, 3
        (4, 0x76),
        (5, 0x37), //                       jbe +0x37   <- opcode at +4
        (6, 0x4c),
        (7, 0x8b),
        (8, 0x74),
        (9, 0x24),
        (10, 0x48), // mov r14, [rsp+0x48]
    ];
    patch_bytes("final_gate", sig, &EXPECT, &[(4, 0xEB)])
}

// The tick's own finals cap: `run_tick` recounts owned finals after an approved
// purchase and skips it at `cmp rax,3 / ja`. Raising the imm to `slots - 1`
// moves the cap rather than removing it; re-find it by `cmp rax,3` followed
// (within a load or two) by `ja rel32`, then the gold read `[athlete+0x888]`
// and the `[vt+0x68]` price call, and re-read the frame slots, which move
// every update.
unsafe fn patch_tick_finals_cap(slots: u8) -> String {
    let sig = exe_base_addr() + 0x1c3e091; // 0.8.0: run_tick 0x1c378e0 +0x67b1 (0.8.0-beta: 0x1bd4333, 0.7.4: 0x1a01d03)
    // 0.7.2 through 0.8.0 schedule a load between the compare and the jump; through 0.7.1
    // it was `cmp rax,3 / ja rel32 / mov r9,[rbp+disp]`.
    const EXPECT: [(usize, u8); 17] = [
        (0, 0x48),
        (1, 0x83),
        (2, 0xf8),
        (3, 0x03), //                cmp rax, 3   <- imm at +3
        (4, 0x48),
        (5, 0x8b),
        (6, 0x9d),
        (7, 0x88),
        (8, 0x5f),
        (9, 0x00),
        (10, 0x00), // mov rbx, [rbp+0x5f88] (0.8.0-beta: 0x5f40; 0.7.4: 0x5fa8; 0.7.2, 0.7.3: 0x5fb8)
        (11, 0x0f),
        (12, 0x87),
        (13, 0x6c),
        (14, 0x03),
        (15, 0x00),
        (16, 0x00), // ja rel32 (0.7.1: then mov r9,[rbp+0x5bf8]; 0.7.0: 0x5670)
    ];
    patch_bytes("tick_finals_cap", sig, &EXPECT, &[(3, slots - 1)])
}

// In-match row floor: `cmp rax,5 / mov ecx,4 / cmovae rcx,rax` is `max(4, most
// items owned)`, and both immediates move so it stays `max(rax, slots)`.
// Nothing else reads the count, and the fill loop already draws slots past a
// player's items empty.
//
// Pinned by a masked form (the two `[rbp+disp32]` byte loads ahead of it),
// since the bare `max` idiom has dozens of hits; that is also how to re-find
// it.
unsafe fn patch_row_floor(slots: u8) -> String {
    let sig = exe_base_addr() + 0x84eee5; // 0.8.0: ingame mega-function 0x8484c0 +0x6a25 (0.8.0-beta: 0xbdc2f5, 0.7.4: 0xbf47e5)
    // 0.7.4 inlined the row counter (0.7.3's call 0xcf0640, a max over the PlayerViewInfo buckets): its loop
    // exits with `je` straight onto this clamp, with the count in r9. Through 0.7.3 the site was
    // `mov bl,[rbp+d] / mov r14b,[rbp+d] / cmp rax,5 / mov ecx,4 / cmovae rcx,rax`, imms at +16/+18.
    const EXPECT: [(usize, u8); 13] = [
        (0, 0x49),
        (1, 0x83),
        (2, 0xf9),
        (3, 0x05), //  cmp r9, 5     <- imm at +3
        (4, 0xb8),
        (5, 0x04),
        (6, 0x00),
        (7, 0x00),
        (8, 0x00), //  mov eax, 4    <- imm at +5
        (9, 0x49),
        (10, 0x0f),
        (11, 0x43),
        (12, 0xc1), // cmovae rax, r9
    ];
    patch_bytes("row_floor", sig, &EXPECT, &[(3, slots + 1), (5, slots)])
}

// Match-result row floor, the same change on that screen's own count (`cmp
// rdx,5 / mov ecx,4 / cmovb rdx,rcx / test al,1 / cmove rdx,rcx`). One count
// serves all ten rows, so surplus slots are already drawn empty; the 19-byte
// form is unique in .text.
unsafe fn patch_result_row_floor(slots: u8) -> String {
    let sig = exe_base_addr() + 0x9fd42c; // 0.8.0: match-result screen builder 0x9f9ea0 +0x358c (0.8.0-beta: 0xd7e8a6, 0.7.4: 0xcffbcf)
    const EXPECT: [(usize, u8); 19] = [
        (0, 0x48),
        (1, 0x83),
        (2, 0xfa),
        (3, 0x05), //      cmp rdx, 5   <- imm at +3
        (4, 0xb9),
        (5, 0x04),
        (6, 0x00),
        (7, 0x00),
        (8, 0x00), // mov ecx, 4 <- imm at +5
        (9, 0x48),
        (10, 0x0f),
        (11, 0x42),
        (12, 0xd1), //   cmovb rdx, rcx
        (13, 0xa8),
        (14, 0x01), //                          test al, 1
        (15, 0x48),
        (16, 0x0f),
        (17, 0x44),
        (18, 0xd1), //  cmove rdx, rcx
    ];
    patch_bytes(
        "result_row_floor",
        sig,
        &EXPECT,
        &[(3, slots + 1), (5, slots)],
    )
}

// ===========================================================================
//  Server item settings: the mod items, lifted out for a settings write
// ===========================================================================
//
// `setting_set_json` on the item settings rebuilds `mod_items` from JSON and
// drops the old entries, and with them each entry's mod item object
// (`O_MOD_ITEM_OBJECT`), whose absence the game reads as inactive. So the
// `Vec` is emptied for the write and its three words put back after, entries
// untouched.
//
// The constants are checked against the server's own list before anything is
// written, and used only behind the version gate
// (`driver::lift_server_mod_items`).

// Where the server call's host state keeps its `Database` (the vtable's
// `setting_set_json` loads it with `mov rcx,[rdi+0x10]`).
const O_SERVER_STATE_DATABASE: usize = 0x10;

// The Database's `mod_items` `Vec` (cap, ptr, len), found where the settings
// handler drops the old list.
const O_DATABASE_MOD_ITEMS: usize = 0x16d98; // 0.8.0: the settings handler 0x3c37490 drops it inline at +0x6f6, `lea rax,[r12+0x16d98]` (0.8.0-beta: 0x16d40, 0.7.0-beta..0.7.4: 0x16890, 0.6.4: 0x166e8); beta2 drops it in a callee, rcx = Database+0x13868, list at +0x3028

// Size of one `ModItemEntry` (0.6.3: `lea rsi,[rcx+0x1a8]` steps that drop
// loop). Its key, a `String`, is the first field: capacity, pointer, length.
const MOD_ITEM_ENTRY_SIZE: usize = 0x1a8;

// Where an entry holds the mod's item object: data pointer, then vtable.
const O_MOD_ITEM_OBJECT: usize = 0x190;

// An empty `Vec<ModItemEntry>`: no capacity, the dangling pointer of an
// 8-aligned type, no length. What `Vec::new()` is, and what the host's own
// code leaves where it deserializes an empty list.
const EMPTY_VEC: [u64; 3] = [0, 8, 0];

// The server's mod items, out of its item settings until this is dropped.
pub(crate) struct ModItemsLift {
    // Address of the `Vec`'s three words in the Database.
    header: usize,
    // What they held.
    taken: [u64; 3],
}

impl Drop for ModItemsLift {
    // Puts the list back whatever the write came to: accepted or refused, these
    // three words now hold an empty list that owns nothing.
    fn drop(&mut self) {
        unsafe {
            for (word, &value) in self.taken.iter().enumerate() {
                wr_u64(self.header + word * 8, value);
            }
        }
    }
}

// Empties the server's `mod_items` and returns what puts it back. Only when the
// memory there is exactly the list `keys` reports (same length, every key in
// place); `None` otherwise, and the caller must not write.
//
// # Safety
//
// Only from inside a server hook, on its thread, where the host itself replaces
// these settings.
unsafe fn lift_server_mod_items(state: usize, keys: &[String]) -> Option<ModItemsLift> {
    if keys.is_empty() {
        return None;
    }
    let database = safe_read_u64(state.checked_add(O_SERVER_STATE_DATABASE)?)? as usize;
    let header = database.checked_add(O_DATABASE_MOD_ITEMS)?;
    let capacity = safe_read_u64(header)?;
    let entries = safe_read_u64(header + 8)? as usize;
    let len = safe_read_u64(header + 16)?;
    if len != keys.len() as u64 || capacity < len {
        return None;
    }
    let mut spelled = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        let entry = entries.checked_add(index.checked_mul(MOD_ITEM_ENTRY_SIZE)?)?;
        let text = safe_read_u64(entry + 8)? as usize;
        let text_len = safe_read_u64(entry + 16)? as usize;
        // The object's two words must be there to read as well, or this is
        // not an array of entries this size.
        safe_read_u64(entry + O_MOD_ITEM_OBJECT + 8)?;
        if text_len != key.len()
            || !safe_read_bytes(text, text_len, &mut spelled)
            || spelled != key.as_bytes()
        {
            return None;
        }
    }
    if !writable(header, EMPTY_VEC.len() * 8) {
        return None;
    }
    for (word, &value) in EMPTY_VEC.iter().enumerate() {
        wr_u64(header + word * 8, value);
    }
    Some(ModItemsLift {
        header,
        taken: [capacity, entries as u64, len],
    })
}

// ===========================================================================
//  Build routes (Smart Builds rule 18)
// ===========================================================================
//
// The route picker, buy_item's resolver, draws what to buy toward the build
// target from the match's RNG: a new item from every tier-0 item that can
// build into the target, an upgrade from the held item's next steps that still
// can, each with even odds (`previous_tier` order plays no part). Its detour
// lets the game draw first, so the RNG moves as it always did, then puts in
// the candidate `crate::route_choice` scores highest out of that same set and
// redoes the gold check. Every caller gets that choice: 8 call sites on
// 0.7.0-beta and 0.7.0-beta2, buy_item's among them.
//
// Arguments: rcx the RNG, rdx the athlete, r8/r9 the catalog, then on the
// stack the build entries done, the upgrade flag (1 = upgrade) and the owned
// slot being upgraded. Returns rax 1 = buy, rdx the catalog index.
//
// To re-derive: buy_item's call after the done-count function. It reads the
// build at `O_ATHLETE_BUILD_PTR`/`_LEN` at once and ends on the gold check
// against `O_ATHLETE_GOLD`. On 0.7.0 and its betas (as on 0.6.3) it draws
// through two callees, 0x10b44b0 for a new item and 0x10b4b00 for an upgrade
// on 0.7.2 (0.7.1: 0xf1e8e0 / 0xf1ef30), and those call the graph getter;
// 0.6.4 inlined them.

// Kill switch for rule 18's detour and the lineup and seat notes that feed it.
const ROUTE_CHOICE: bool = true;
// The 0.7.0 betas' is 0.6.3's resolver, the same contract as 0.6.4's: the
// stack arguments at entry+0x28/+0x30/+0x38 and the rax/rdx return, read off
// both.
const ROUTE_PICKER_RVA: usize = 0xf5ebf0; // 0.8.0 (0.8.0-beta: 0x103b210, 0.7.4: 0x107c730); exe2exe strict unique, 917 bytes both, same 48-byte SIG
// 48 bytes, unique in .text: the 8 pushes, `sub rsp,0xa8` and the argument
// moves (no frame pointer on this build), ending on the build pointer read, so
// it changes with `O_ATHLETE_BUILD_PTR`.
const ROUTE_PICKER_SIG: [u8; 48] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xa8,
    0x00, 0x00, 0x00, 0x4d, 0x89, 0xce, 0x4c, 0x89, 0x44, 0x24, 0x40, 0x48, 0x89, 0xd6, 0x48, 0x89,
    0x4c, 0x24, 0x48, 0x4c, 0x8b, 0xac, 0x24, 0x10, 0x01, 0x00, 0x00, 0x48, 0x8b, 0x9a, 0x78, 0x03,
];
const ROUTE_PICKER_ORIG_LEN: usize = 12; // the 8 pushes, an instruction boundary
// The route graph's cache getter: rcx its thread-local key, rdx/r8 the
// catalog -> the graph `Rc` with its strong count raised. 0.8.0 is back to
// 0.6.4's form (key in rcx, `lea rcx,[rip+key]` before every call); 0.7.0
// through 0.8.0-beta inlined the key and took the catalog in rcx/rdx. On 0.8.0
// it is the upgrade path's `lea rcx,[key] / mov rdx,rdi / mov r8,rsi / call`
// at +0x9b (and the new-item path's at +0x63).
const ROUTE_GRAPH_RVA: usize = 0x1fa5790; // 0.8.0 (0.8.0-beta: 0x213d830, 0.7.4: 0x162f9c0); 693 bytes (0.8.0-beta: 1609), six callers, all with the same key
const ROUTE_GRAPH_SIG: [u8; 48] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xe8,
    0x00, 0x00, 0x00, 0x48, 0x8d, 0xac, 0x24, 0x80, 0x00, 0x00, 0x00, 0x48, 0xc7, 0x45, 0x60, 0xfe,
    0xff, 0xff, 0xff, 0x4c, 0x89, 0xc7, 0x48, 0x89, 0xd3, 0x48, 0x89, 0xc8, 0x31, 0xc9, 0xff, 0x10,
];
// The getter's key, whose first word is the key's accessor (a frameless leaf
// that returns the thread-local slot). Checked before every install.
const ROUTE_GRAPH_KEY_RVA: usize = 0x49ea090; // 0.8.0
const ROUTE_GRAPH_KEY_ACCESSOR_RVA: usize = 0x2180fc0; // 0.8.0
// The graph, from the `Rc`'s start (strong count at +0): the next steps of
// every item (`Vec<Vec<usize>>`, its pointer and length), a byte per item the
// picker requires set, and a bit matrix of what builds into what (row = item,
// bit = target, an item reaching itself).
const O_GRAPH_NEXT_PTR: usize = 0x18;
const O_GRAPH_NEXT_LEN: usize = 0x20;
const O_GRAPH_FLAGS_PTR: usize = 0x30;
const O_GRAPH_FLAGS_LEN: usize = 0x38;
const O_GRAPH_REACH_PTR: usize = 0x48;
const O_GRAPH_REACH_LEN: usize = 0x50; // in words
const O_GRAPH_REACH_STRIDE: usize = 0x58; // words per row
// The athlete's gold: the picker's last check, `mov rsi,[rsi+0x9a8]`.
const O_ATHLETE_GOLD: usize = 0x9a8; // 0.8.0 (0.8.0-beta: 0x8e8, 0.7.0-beta2..0.7.4: 0x888, 0.6.4: 0x868)
// Catalog vtable slots the picker calls: the step's price and the tier.
const VT_PRICE: usize = 0x68;
const VT_TIER: usize = 0x70;
// The longest champion key read.
const CHAMP_NAME_MAX: usize = 48;

static ROUTE_INSTALLED: AtomicU64 = AtomicU64::new(0); // 0 untried, 1 installed, 2 failed

fn install_route_hook() {
    if !ROUTE_CHOICE {
        return;
    }
    let state = ROUTE_INSTALLED.load(Ordering::Relaxed);
    if state == 1 {
        return;
    }
    // See `install_retry_due`.
    static RETRY: AtomicU64 = AtomicU64::new(0);
    if state == 2 && !install_retry_due(&RETRY) {
        return;
    }
    let r = unsafe {
        if route_graph_ok() {
            install_post_hook(
                ROUTE_PICKER_RVA,
                ROUTE_PICKER_ORIG_LEN,
                &ROUTE_PICKER_SIG,
                route_fixup as *const () as usize,
            )
        } else {
            Err("route graph getter mismatch")
        }
    };
    ROUTE_INSTALLED.store(if r.is_ok() { 1 } else { 2 }, Ordering::Relaxed);
    crate::match_builds::log("routes.install", || {
        format!("route picker @ {ROUTE_PICKER_RVA:#x}: {r:?}")
    });
}

// Whether the graph getter is where this build has it; the detour is not
// installed otherwise, since it reads the graph through it.
unsafe fn route_graph_ok() -> bool {
    let base = exe_base_addr();
    let getter = base + ROUTE_GRAPH_RVA;
    readable(getter, ROUTE_GRAPH_SIG.len())
        && (0..ROUTE_GRAPH_SIG.len()).all(|i| *((getter + i) as *const u8) == ROUTE_GRAPH_SIG[i])
        && safe_read_u64(base + ROUTE_GRAPH_KEY_RVA)
            == Some((base + ROUTE_GRAPH_KEY_ACCESSOR_RVA) as u64)
}

// Installs a detour that runs after the original. The stub calls the original
// (its relocated first `orig_len` bytes, then a jump back) with the arguments
// it was entered with, three stack arguments included, then
// `fixup(regs, stack, caller)`: `regs` = [rcx, rdx, r8, r9, rax, rdx], the
// last two the original's return pair, which the fixup may rewrite; `stack` =
// the three stack arguments; `caller` = the return address. Then it returns
// that pair. Only volatile registers are touched.
unsafe fn install_post_hook(
    rva: usize,
    orig_len: usize,
    sig: &[u8],
    fixup: usize,
) -> Result<usize, &'static str> {
    let base = exe_base_addr();
    if base == 0 {
        return Err("module 0");
    }
    if orig_len < 12 || orig_len > sig.len() {
        return Err("orig_len");
    } // the entry patch is 12B (movabs+jmp), over bytes the signature proves
    let fn_addr = base + rva;
    if !readable(fn_addr, sig.len()) {
        return Err("unreadable");
    }
    if (0..sig.len()).any(|i| *((fn_addr + i) as *const u8) != sig[i]) {
        return Err("signature mismatch");
    }
    const MEM_CR: u32 = 0x1000 | 0x2000;
    const RWX: u32 = 0x40;
    let stub = VirtualAlloc(0, 256, MEM_CR, RWX);
    if stub == 0 {
        return Err("VirtualAlloc");
    }
    // Frame of 0x78 (entry rsp is 8 off 16, so calls from it are aligned):
    // +0x00 shadow space, +0x20 the stack arguments passed on, +0x40 rcx rdx
    // r8 r9, +0x60 rax rdx returned. The caller's frame starts at +0x78 (the
    // return address), its stack arguments at +0xa0.
    let mut s: Vec<u8> = Vec::new();
    s.extend_from_slice(&[0x48, 0x83, 0xec, 0x78]); // sub rsp, 0x78
    s.extend_from_slice(&[0x48, 0x89, 0x4c, 0x24, 0x40]); // mov [rsp+0x40], rcx
    s.extend_from_slice(&[0x48, 0x89, 0x54, 0x24, 0x48]); // mov [rsp+0x48], rdx
    s.extend_from_slice(&[0x4c, 0x89, 0x44, 0x24, 0x50]); // mov [rsp+0x50], r8
    s.extend_from_slice(&[0x4c, 0x89, 0x4c, 0x24, 0x58]); // mov [rsp+0x58], r9
    for (from, to) in [(0xa0u8, 0x20u8), (0xa8, 0x28), (0xb0, 0x30)] {
        s.extend_from_slice(&[0x48, 0x8b, 0x84, 0x24, from, 0x00, 0x00, 0x00]); // mov rax, [rsp+from]
        s.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, to]); // mov [rsp+to], rax
    }
    s.extend_from_slice(&[0x48, 0xb8]); // movabs rax, trampoline (filled in below)
    let tramp_at = s.len();
    s.extend_from_slice(&0usize.to_le_bytes());
    s.extend_from_slice(&[0xff, 0xd0]); // call rax
    s.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, 0x60]); // mov [rsp+0x60], rax
    s.extend_from_slice(&[0x48, 0x89, 0x54, 0x24, 0x68]); // mov [rsp+0x68], rdx
    s.extend_from_slice(&[0x48, 0x8d, 0x4c, 0x24, 0x40]); // lea rcx, [rsp+0x40]
    s.extend_from_slice(&[0x48, 0x8d, 0x94, 0x24, 0xa0, 0x00, 0x00, 0x00]); // lea rdx, [rsp+0xa0]
    s.extend_from_slice(&[0x4c, 0x8b, 0x44, 0x24, 0x78]); // mov r8, [rsp+0x78]
    s.extend_from_slice(&[0x48, 0xb8]);
    s.extend_from_slice(&fixup.to_le_bytes()); // movabs rax, fixup
    s.extend_from_slice(&[0xff, 0xd0]); // call rax
    s.extend_from_slice(&[0x48, 0x8b, 0x44, 0x24, 0x60]); // mov rax, [rsp+0x60]
    s.extend_from_slice(&[0x48, 0x8b, 0x54, 0x24, 0x68]); // mov rdx, [rsp+0x68]
    s.extend_from_slice(&[0x48, 0x83, 0xc4, 0x78]); // add rsp, 0x78
    s.push(0xc3); // ret
    // The trampoline: the relocated bytes (position-independent), then back
    // into the function through r11, which is neither an argument nor kept.
    let tramp = stub + s.len();
    s[tramp_at..tramp_at + 8].copy_from_slice(&tramp.to_le_bytes());
    let mut orig = vec![0u8; orig_len];
    core::ptr::copy_nonoverlapping(fn_addr as *const u8, orig.as_mut_ptr(), orig_len);
    s.extend_from_slice(&orig);
    s.extend_from_slice(&[0x49, 0xbb]);
    s.extend_from_slice(&(fn_addr + orig_len).to_le_bytes()); // movabs r11, fn + orig_len
    s.extend_from_slice(&[0x41, 0xff, 0xe3]); // jmp r11
    if s.len() > 256 {
        return Err("stub too long");
    }
    core::ptr::copy_nonoverlapping(s.as_ptr(), stub as *mut u8, s.len());
    let mut patch = vec![0x90u8; orig_len];
    patch[0] = 0x48;
    patch[1] = 0xb8;
    patch[2..10].copy_from_slice(&stub.to_le_bytes());
    patch[10] = 0xff;
    patch[11] = 0xe0;
    let mut old: u32 = 0;
    if VirtualProtect(fn_addr, orig_len, RWX, &mut old) == 0 {
        return Err("VirtualProtect");
    }
    core::ptr::copy_nonoverlapping(patch.as_ptr(), fn_addr as *mut u8, orig_len);
    VirtualProtect(fn_addr, orig_len, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), fn_addr, orig_len);
    Ok(stub)
}

// The route picker's fixup ([`install_post_hook`]). Only a draw the game would
// buy is looked at (rax 1); a better candidate replaces it, bought only if the
// gold covers it, as the game would have checked its own.
unsafe extern "win64" fn route_fixup(regs: *mut u64, stack: *const u64, _caller: u64) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if regs.is_null() || stack.is_null() || *regs.add(4) != 1 {
            return;
        }
        let athlete = *regs.add(1) as usize;
        let (catalog, catalog_len) = (*regs.add(2) as usize, *regs.add(3));
        let drawn = *regs.add(5);
        let (done, upgrading, slot) = (*stack, *stack.add(1) == 1, *stack.add(2));
        let Some(better) = route_better(
            athlete,
            catalog,
            catalog_len,
            done,
            upgrading.then_some(slot),
            drawn,
        ) else {
            return;
        };
        let (Some(price), Some(gold)) = (
            catalog_call(catalog, catalog_len, better, VT_PRICE),
            safe_read_u64(athlete + O_ATHLETE_GOLD),
        ) else {
            return;
        };
        *regs.add(5) = better;
        *regs.add(4) = (gold >= price) as u64;
    }));
}

// One question to rule 18: the route from `from` (`u64::MAX` for a new item) to
// `target` for one champion in one lane of one match. Asked again every tick
// an athlete shops, so the answers are kept per thread. The last two are
// whether the editor's rows reach the athlete (`route_choice::note_seat`) and
// which save of the editor's is in force (`build_config::pins_generation`), so
// a changed component focus is asked anew.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RouteAsk {
    catalog_len: u64,
    from: u64,
    target: u64,
    seed: u64,
    side: u64,
    lane: u8,
    champion: u64, // a hash of the key
    reached: bool,
    builds: u64,
}

// What the picker could draw, and the best of it; `best` is empty where the
// draw stands (one candidate, or a tie between all of them).
#[derive(Default)]
struct RouteAnswer {
    candidates: Vec<u64>,
    best: Vec<u64>,
}

const ROUTE_ANSWERS_KEPT: usize = 2048;

thread_local! {
    static ROUTE_ANSWERS: core::cell::RefCell<HashMap<RouteAsk, std::rc::Rc<RouteAnswer>>> =
        core::cell::RefCell::new(HashMap::new());
    // Catalog length -> key -> index, for the item being upgraded.
    static ROUTE_INDEX: core::cell::RefCell<HashMap<u64, HashMap<String, u64>>> =
        core::cell::RefCell::new(HashMap::new());
}

// The candidate to buy in place of `drawn`, or `None` to keep the draw: when
// rule 18 has nothing better, or `drawn` is not among the candidates it found
// (then it has misread the picker, and the game's draw is safer).
unsafe fn route_better(
    athlete: usize,
    catalog: usize,
    catalog_len: u64,
    done: u64,
    upgrading: Option<u64>,
    drawn: u64,
) -> Option<u64> {
    if athlete < 0x10000
        || catalog < 0x10000
        || catalog_len == 0
        || catalog_len > 100_000
        || drawn >= catalog_len
    {
        return None;
    }
    let target = route_target(athlete, catalog_len, done)?;
    let from = match upgrading {
        None => u64::MAX,
        Some(slot) => {
            let items = safe_read_u64(athlete + O_ATHLETE_ITEMS_PTR)? as usize;
            let held = safe_read_u64(athlete + O_ATHLETE_ITEMS_LEN)?;
            let key = catalog_name_in(items, held, slot)?;
            route_index_of(catalog, catalog_len, &key)?
        }
    };
    let mut name = [0u8; CHAMP_NAME_MAX];
    let len = athlete_champion(athlete, &mut name)?;
    let champion = &name[..len];
    let lane = athlete_lane(athlete);
    let (seed, reached) = crate::route_choice::seat(athlete);
    // Whose row the component focus is read from (`route_answer`).
    let (_, _owner_scope) = take_pin_owner(athlete);
    let ask = RouteAsk {
        catalog_len,
        from,
        target,
        seed,
        side: safe_read_u64(athlete + O_ATHLETE_TEAM)?,
        lane: lane.map_or(u8::MAX, |lane| lane as u8),
        champion: {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            champion.hash(&mut hasher);
            hasher.finish()
        },
        reached,
        builds: crate::build_config::pins_generation(),
    };
    let kept = ROUTE_ANSWERS
        .try_with(|answers| answers.borrow().get(&ask).cloned())
        .ok()?;
    let answer = match kept {
        Some(answer) => answer,
        None => {
            // A graph that cannot be read is remembered as "keep the draw" too,
            // rather than read again every tick.
            let answer = std::rc::Rc::new(
                route_answer(
                    catalog,
                    catalog_len,
                    &ask,
                    &String::from_utf8_lossy(champion),
                    lane,
                )
                .unwrap_or_default(),
            );
            let _ = ROUTE_ANSWERS.try_with(|answers| {
                let mut answers = answers.borrow_mut();
                if answers.len() >= ROUTE_ANSWERS_KEPT {
                    answers.clear();
                }
                answers.insert(ask, answer.clone());
            });
            answer
        }
    };
    if answer.best.is_empty() || answer.best.contains(&drawn) || !answer.candidates.contains(&drawn) {
        return None;
    }
    // Between equals, the draw still picks.
    Some(answer.best[(drawn % answer.best.len() as u64) as usize])
}

// The build entry the picker buys toward: the first after `done` of them, as
// it counts (only entries inside the catalog count).
unsafe fn route_target(athlete: usize, catalog_len: u64, done: u64) -> Option<u64> {
    let ptr = safe_read_u64(athlete + O_ATHLETE_BUILD_PTR)? as usize;
    let len = safe_read_u64(athlete + O_ATHLETE_BUILD_LEN)?;
    if ptr < 0x10000 || len > 32 {
        return None;
    }
    let mut skip = done;
    for j in 0..len as usize {
        let entry = safe_read_u64(ptr + j * 8)?;
        if entry >= catalog_len {
            continue;
        }
        if skip == 0 {
            return Some(entry);
        }
        skip -= 1;
    }
    None
}

// Rule 18's answer for `ask`, from the game's own graph; `None` when it cannot
// be read. The champion's row in the Build Editor can lean it towards offensive
// or defensive components (`build_config::Focus`).
unsafe fn route_answer(
    catalog: usize,
    catalog_len: u64,
    ask: &RouteAsk,
    champion: &str,
    lane: Option<crate::build_config::Role>,
) -> Option<RouteAnswer> {
    let focus = if ask.reached {
        crate::build_config::focus_for(champion, lane.unwrap_or_default())
    } else {
        crate::build_config::Focus::Neither
    };
    let graph = RouteGraph::of(catalog, catalog_len)?;
    let target = ask.target;
    // The picker's own two sets: tier-0 items that reach the target, or the
    // held item's next steps that do.
    let candidates: Vec<u64> = if ask.from == u64::MAX {
        (0..catalog_len)
            .filter(|&i| {
                graph.flag(i)
                    && graph.reaches(i, target)
                    && catalog_call(catalog, catalog_len, i, VT_TIER) == Some(0)
            })
            .collect()
    } else {
        graph
            .next(ask.from)
            .into_iter()
            .filter(|&n| graph.flag(n) && graph.reaches(n, target))
            .collect()
    };
    if candidates.len() < 2 {
        return Some(RouteAnswer {
            candidates,
            best: Vec::new(),
        });
    }
    // A jungle starter is a jungler's first buy, whatever the stats say.
    if ask.from == u64::MAX {
        let starters: Vec<u64> = candidates
            .iter()
            .copied()
            .filter(|&c| {
                catalog_name_in(catalog, catalog_len, c)
                    .is_some_and(|key| crate::route_choice::is_jungle_starter(&key))
            })
            .collect();
        if !starters.is_empty() && starters.len() < candidates.len() {
            return Some(RouteAnswer {
                candidates,
                best: starters,
            });
        }
    }
    let enemies = crate::route_choice::enemy_damage(ask.seed, ask.side, champion);
    let weights = crate::route_choice::Weights::new(champion, lane, enemies).focused(focus);
    let table = crate::route_choice::route_table();
    let mut scores = RouteScores::default();
    let scored: Vec<(u64, f64)> = candidates
        .iter()
        .map(|&c| {
            let score = scores.route(&graph, catalog, catalog_len, c, target, &table, &weights, 0);
            (c, score)
        })
        .collect();
    let top = scored
        .iter()
        .map(|&(_, score)| score)
        .fold(f64::NEG_INFINITY, f64::max);
    let margin = 1e-6 * top.abs().max(1.0);
    let mut best: Vec<u64> = scored
        .iter()
        .filter(|&&(_, score)| score >= top - margin)
        .map(|&(c, _)| c)
        .collect();
    if best.len() == candidates.len() {
        best.clear();
    }
    crate::match_builds::log("routes", || {
        let name = |i: u64| catalog_name_in(catalog, catalog_len, i).unwrap_or_else(|| i.to_string());
        format!(
            "{champion} lane={lane:?} focus={focus:?} seed={:#x} side={} enemies(AD,AP)={enemies:?} {} -> {}: {} => {}",
            ask.seed,
            ask.side,
            if ask.from == u64::MAX {
                "new".to_string()
            } else {
                name(ask.from)
            },
            name(target),
            scored
                .iter()
                .map(|&(c, score)| format!("{}={score:.0}", name(c)))
                .collect::<Vec<_>>()
                .join(" "),
            if best.is_empty() {
                "the draw".to_string()
            } else {
                best.iter().map(|&c| name(c)).collect::<Vec<_>>().join("|")
            }
        )
    });
    Some(RouteAnswer { candidates, best })
}

// Scores of one decision's items and routes, each worked out once.
#[derive(Default)]
struct RouteScores {
    items: HashMap<u64, f64>,
    routes: HashMap<u64, f64>,
}

impl RouteScores {
    // What the route from `node` on to `target` is worth: `node`'s stats plus
    // the best way on. The target's own stats are left out, since every route
    // ends on them.
    #[allow(clippy::too_many_arguments)]
    unsafe fn route(
        &mut self,
        graph: &RouteGraph,
        catalog: usize,
        catalog_len: u64,
        node: u64,
        target: u64,
        table: &crate::route_choice::RouteTable,
        weights: &crate::route_choice::Weights,
        depth: u32,
    ) -> f64 {
        if let Some(&score) = self.routes.get(&node) {
            return score;
        }
        let own = match self.items.get(&node) {
            Some(&score) => score,
            None => {
                let score = catalog_name_in(catalog, catalog_len, node)
                    .map_or(0.0, |key| crate::route_choice::item_score(table, &key, weights));
                self.items.insert(node, score);
                score
            }
        };
        // Item trees are a few steps deep; the cap only guards a bad read.
        let mut on: Option<f64> = None;
        if depth < 8 {
            for next in graph.next(node) {
                let score = if next == target {
                    0.0
                } else if graph.flag(next) && graph.reaches(next, target) {
                    self.route(graph, catalog, catalog_len, next, target, table, weights, depth + 1)
                } else {
                    continue;
                };
                on = Some(on.map_or(score, |best: f64| best.max(score)));
            }
        }
        let score = own + on.unwrap_or(0.0);
        self.routes.insert(node, score);
        score
    }
}

// The game's route graph for a catalog, read through its cache.
struct RouteGraph {
    next: usize,
    next_len: u64,
    flags: Vec<u8>,
    reach: usize,
    reach_len: u64,
    stride: u64,
}

impl RouteGraph {
    unsafe fn of(catalog: usize, catalog_len: u64) -> Option<Self> {
        let base = exe_base_addr();
        let getter: unsafe extern "win64" fn(usize, usize, usize) -> usize =
            core::mem::transmute(base + ROUTE_GRAPH_RVA);
        let rc = getter(base + ROUTE_GRAPH_KEY_RVA, catalog, catalog_len as usize);
        if rc < 0x10000 {
            return None;
        }
        // The reference goes straight back: the cache keeps its own, and
        // nothing below touches the cache. Under two, the cache would not, and
        // the graph is left alone (one reference leaked) rather than freed.
        let strong = safe_read_u64(rc)?;
        if strong < 2 {
            return None;
        }
        wr_u64(rc, strong - 1);
        let flags_ptr = safe_read_u64(rc + O_GRAPH_FLAGS_PTR)? as usize;
        let flags_len = safe_read_u64(rc + O_GRAPH_FLAGS_LEN)? as usize;
        let mut flags = Vec::new();
        if flags_len == 0 || !safe_read_bytes(flags_ptr, flags_len, &mut flags) {
            return None;
        }
        Some(Self {
            next: safe_read_u64(rc + O_GRAPH_NEXT_PTR)? as usize,
            next_len: safe_read_u64(rc + O_GRAPH_NEXT_LEN)?,
            flags,
            reach: safe_read_u64(rc + O_GRAPH_REACH_PTR)? as usize,
            reach_len: safe_read_u64(rc + O_GRAPH_REACH_LEN)?,
            stride: safe_read_u64(rc + O_GRAPH_REACH_STRIDE)?,
        })
    }

    // Whether the picker considers item `i` at all.
    fn flag(&self, i: u64) -> bool {
        self.flags.get(i as usize).is_some_and(|&flag| flag != 0)
    }

    // Whether item `i` builds into `target` (or is it).
    unsafe fn reaches(&self, i: u64, target: u64) -> bool {
        if target as usize >= self.flags.len() {
            return false;
        }
        let word = i * self.stride + (target >> 6);
        word < self.reach_len
            && safe_read_u64(self.reach + word as usize * 8)
                .is_some_and(|bits| (bits >> (target & 63)) & 1 != 0)
    }

    // Item `i`'s next steps.
    unsafe fn next(&self, i: u64) -> Vec<u64> {
        if i >= self.next_len || self.next < 0x10000 {
            return Vec::new();
        }
        let entry = self.next + i as usize * 24;
        let (Some(ptr), Some(len)) = (safe_read_u64(entry + 8), safe_read_u64(entry + 0x10)) else {
            return Vec::new();
        };
        if ptr < 0x10000 || len > 64 {
            return Vec::new();
        }
        (0..len as usize)
            .filter_map(|j| safe_read_u64(ptr as usize + j * 8))
            .collect()
    }
}

// Catalog index of the entry named `key`, whatever its tier (unlike
// [`scan_catalog_index`], which wants a recipe). Kept per thread by catalog
// length and checked by name before use.
unsafe fn route_index_of(catalog: usize, catalog_len: u64, key: &str) -> Option<u64> {
    let kept = ROUTE_INDEX
        .try_with(|index| {
            index
                .borrow()
                .get(&catalog_len)
                .and_then(|keys| keys.get(key).copied())
        })
        .ok()
        .flatten();
    if let Some(i) = kept {
        if catalog_entry_named(catalog, catalog_len, i, key.as_bytes()) {
            return Some(i);
        }
    }
    let found = (0..catalog_len).find(|&i| catalog_entry_named(catalog, catalog_len, i, key.as_bytes()))?;
    let _ = ROUTE_INDEX.try_with(|index| {
        let mut index = index.borrow_mut();
        if index.len() >= 8 {
            index.clear();
        }
        index.entry(catalog_len).or_default().insert(key.to_string(), found);
    });
    Some(found)
}

// Getters `catalog_call` has proven to be code; their own ring, so they never
// push out the name getters.
static ROUTE_GETTERS: [AtomicUsize; 32] = [const { AtomicUsize::new(0) }; 32];
static ROUTE_GETTER_NEXT: AtomicUsize = AtomicUsize::new(0);

// Catalog entry `idx`'s answer from the getter in its vtable `slot`
// ([`VT_PRICE`], [`VT_TIER`]).
unsafe fn catalog_call(data: usize, len: u64, idx: u64, slot: usize) -> Option<u64> {
    if idx >= len || data < 0x10000 {
        return None;
    }
    let e = data + (idx as usize) * 16;
    let edata = safe_read_u64(e)? as usize;
    let evt = safe_read_u64(e + 8)? as usize;
    if edata < 0x10000 || evt < 0x10000 {
        return None;
    }
    let getter = safe_read_u64(evt + slot)? as usize;
    if !proven_code(&ROUTE_GETTERS, &ROUTE_GETTER_NEXT, getter) {
        return None;
    }
    let getter: unsafe extern "win64" fn(usize) -> usize = core::mem::transmute(getter);
    Some(getter(edata) as u64)
}

// The champion `athlete` plays, into `name`; its length. VEH-guarded.
unsafe fn athlete_champion(athlete: usize, name: &mut [u8; CHAMP_NAME_MAX]) -> Option<usize> {
    let ptr = safe_read_u64(athlete + O_ATHLETE_CHAMP_PTR)? as usize;
    let len = safe_read_u64(athlete + O_ATHLETE_CHAMP_LEN)? as usize;
    if ptr < 0x10000 || len == 0 || len > CHAMP_NAME_MAX {
        return None;
    }
    safe_copy(name.as_mut_ptr(), ptr as *const u8, len).then_some(len)
}

// ═══════════════════════════════════════════════════════════════════════════
//  Game version gate: on any other build every feature disables itself
// ═══════════════════════════════════════════════════════════════════════════
//
// This half depends on hardcoded RVAs, byte patches and struct offsets, so on
// a mismatch not one hook or patch is installed. Two checks: the exe's size,
// and the entry prologues of hooks no other mod shares.
const GAME_EXE_SIZE_080: u64 = 103_913_984; // 0.8.0 (0.8.0-beta: 101_949_952, 0.7.4: 94_511_104, 0.7.3: 94_547_968)
static VERSION_MSG: Mutex<String> = Mutex::new(String::new());
// Decides whether this is the one game build this half is pinned to. Called once from init.
fn check_game_version() -> bool {
    let mut why = String::new();
    // (1) exe size
    let size_ok = match exe_path().and_then(|p| fs::metadata(p).ok()) {
        Some(m) => {
            let sz = m.len();
            if sz == GAME_EXE_SIZE_080 {
                true
            } else {
                why = format!(
                    "exe size mismatch: {}B (0.8.0 = {}B)",
                    sz, GAME_EXE_SIZE_080
                );
                false
            }
        }
        None => {
            why = "could not read the exe path or its metadata".into();
            false
        }
    };
    // (2) Entry prologues. An entry already in hook form (`movabs rax; jmp
    // rax`) passes: another mod's, or ours after a re-init.
    let proto_ok = if size_ok {
        let base = exe_base_addr();
        if base == 0 {
            why = "module base 0".into();
            false
        } else {
            // Only hooks no other mod shares: serpen may chain onto the
            // launcher first, so its entry is no evidence.
            let checks: [(&str, usize, &[u8]); 2] = [
                ("BUY", RVA_BUY_ITEM, &BUY_PROLOGUE),
                ("SEEDCTOR", SEEDCTOR_RVA, &SEEDCTOR_PROLOGUE),
            ];
            let mut ok = true;
            for (nm, rva, want) in checks.iter() {
                let a = base + rva;
                if !unsafe { readable(a, want.len().max(12)) } {
                    why = format!("{}: could not read the entry point @{:#x}", nm, rva);
                    ok = false;
                    break;
                }
                // An already-hooked entry (movabs rax,imm64 ; jmp rax) = normal (ours or another mod's) -> check passes
                let hooked = unsafe {
                    *(a as *const u8) == 0x48
                        && *((a + 1) as *const u8) == 0xb8
                        && *((a + 10) as *const u8) == 0xff
                        && *((a + 11) as *const u8) == 0xe0
                };
                if hooked {
                    continue;
                }
                let hit = (0..want.len()).all(|i| unsafe { *((a + i) as *const u8) } == want[i]);
                if !hit {
                    why = format!("{}: prologue mismatch @{:#x}", nm, rva);
                    ok = false;
                    break;
                }
            }
            ok
        }
    } else {
        false
    };
    let ok = size_ok && proto_ok;
    *VERSION_MSG.lock().unwrap_or_else(|e| e.into_inner()) = if ok {
        "0.8.0 confirmed - active".to_string()
    } else {
        format!("version mismatch -> this half is fully disabled ({})", why)
    };
    ok
}

// Whether the tactics half is active; the host consults this before routing
// anything here. The gate is all that stands between a game update and patching
// the wrong code, since the host mod itself loads on any version.
fn tactics_init() -> bool {
    // The VEH first: until it is registered every guarded read fails, which
    // once left every hook silently inert.
    seh_install();

    let version_ok = check_game_version();
    crate::own_team_log::line(|| {
        format!(
            "version gate: {}",
            VERSION_MSG.lock().unwrap_or_else(|e| e.into_inner())
        )
    });
    if !version_ok {
        let msg = VERSION_MSG
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // Written once so the user can tell why this half is off, with the
        // other trace files (`TRACE_FILES`).
        if TRACE_FILES {
            if let Some(d) = mod_dir() {
                let _ = fs::create_dir_all(&d);
                let _ = fs::write(
                    d.join("version_gate.txt"),
                    format!(
                        "{}

This half of the mod (own-team-only builds and the 5th and 6th item slots) works only on the
game version it was made for. If the game has updated, please wait for a mod update. The rest
of the mod is unaffected.
",
                        msg
                    ),
                );
            }
        }
        return false;
    }
    // The patch report: every patch skips silently on a mismatch, so without it
    // "the signature moved" and "it works" look the same. Written when
    // `TRACE_FILES` is on.
    let mut patch_report = String::new();
    // * 5th and 6th item slots.
    if EXTRA_SLOT_PATCHES && crate::build_config::picker_slots() > 4 {
        let slots = crate::build_config::picker_slots().min(15) as u8;
        let rg = unsafe { patch_final_gate() };
        patch_report.push_str(&format!("patch_final_gate: {rg}\n"));
        let rt = unsafe { patch_tick_finals_cap(slots) };
        patch_report.push_str(&format!("patch_tick_cap  : {rt}\n"));
        let rr = unsafe { patch_row_floor(slots) };
        patch_report.push_str(&format!("patch_row_floor : {rr}\n"));
        let rm = unsafe { patch_result_row_floor(slots) };
        patch_report.push_str(&format!("patch_result_flr: {rm}\n"));
    }
    if TRACE_FILES {
        if let Some(d) = mod_dir() {
            let _ = fs::create_dir_all(&d);
            let _ = fs::write(d.join("4items_patches.txt"), &patch_report);
        }
    }
    // Asked here, where a file read costs nothing, and not first on a sim
    // thread inside the buy detour.
    let _ = control_enabled();
    true
}
