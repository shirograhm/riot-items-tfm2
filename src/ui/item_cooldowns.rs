//! How long an item still has on its cooldown, as seconds over its darkened
//! icon in the in-match player rows, the way the game shows a skill's.
//!
//! Items report from their `update` ([`note`], [`note_lasting`]); what is kept
//! is the tick each cooldown is over on, in `item_counts`' record of the
//! on-screen match, so it is drawn as of the match clock like the counts are.
//! Left out: cooldowns kept per enemy (Eclipse, Sundered Sky, Night Harvester,
//! Stormsurge, Heartsteel), which are no one number, and Spellblade's 1.5 s.
//!
//! Not seen in game yet. [`ENABLED`] turns all of it off.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use mod_api_stable::{StableClient, StableSim};

use super::item_counts::{self, SYNC_EVERY};
use crate::TICKS_PER_SECOND;

// Whether cooldowns are noted and drawn at all.
const ENABLED: bool = true;

// Notes the ticks `player`'s item `key` has left on a cooldown that is over by
// the respawn, or stands still through a death: nothing is shown while dead.
pub(crate) fn note(
    ctx: &StableSim<'_>,
    player: usize,
    key: &'static str,
    left: impl FnOnce() -> usize,
) {
    note_as(ctx, player, key, true, left);
}

// [`note`] for a cooldown that keeps running while the carrier is dead.
pub(crate) fn note_lasting(
    ctx: &StableSim<'_>,
    player: usize,
    key: &'static str,
    left: impl FnOnce() -> usize,
) {
    note_as(ctx, player, key, false, left);
}

fn note_as(
    ctx: &StableSim<'_>,
    player: usize,
    key: &'static str,
    ends_with_death: bool,
    left: impl FnOnce() -> usize,
) {
    if !ENABLED {
        return;
    }
    item_counts::note_as(ctx, player, key, ends_with_death, |seat| &mut seat.cooldowns, || {
        match left() {
            0 => 0,
            left => (ctx.tick() + left) as u64,
        }
    });
}

// The ticks left of the buff `name` on the champion of `player`, for a cooldown
// that is kept as one (`crate::BuffMarks`).
pub(crate) fn buff_left(ctx: &StableSim<'_>, player: usize, name: &str) -> usize {
    ctx.get_player(player)
        .and_then(|player| player.champion())
        .and_then(|champion| {
            (0..champion.buff_count())
                .filter_map(|index| champion.buff_at(index))
                .filter(|buff| buff.name() == name)
                .map(|buff| buff.duration_tick)
                .max()
        })
        .unwrap_or(0)
}

// What a cooldown over on tick `over` says at tick `shown`: whole seconds,
// rounded up, so "1" is the last thing it says.
fn seconds_left(over: u64, shown: usize) -> Option<String> {
    let left = (over as usize).checked_sub(shown).filter(|left| *left > 0)?;
    Some(((left as f64 / TICKS_PER_SECOND).ceil() as usize).to_string())
}

// The shade's name in its slot and the number's in the shade, and the two of
// them, with `%TEXT%` for the number: as big as the slot's icon, the number
// styled like the game's skill cooldown, and neither taking events so the slot
// still answers the cursor.
const SHADE: &str = "riot_cooldown";
const NUMBER: &str = "value";
const SHADE_SOURCE: &str = r##"riot_cooldown:color {
  anchor_x: 0.5;
  pivot_x: 0.5;
  anchor_y: 0.5;
  pivot_y: 0.5;

  width: 36px;
  height: 36px;

  color: #000000a0;
  ignore_event: true;

  #value:label {
    palette: false;
    @"asset/base/style/main#bold_label";

    width: 100%;
    height: 100%;
    size: 16;

    color: #e8e8e8ff;
    outline: 1;
    outline_color: #000000ff;

    align_x: Center;
    align_y: Center;

    text: "%TEXT%";
    ignore_event: true;
  }
}
"##;

// The slots now under a shade, by path.
static SHADED: Mutex<Vec<String>> = Mutex::new(Vec::new());

// Draws every cooldown of the match on screen over its item's icon, and takes
// off the ones that are over. Every [`SYNC_EVERY`]th frame; the shades are
// looked up each time, since game code respawns slots without them.
pub(crate) fn sync(ctx: &mut StableClient<'_>) {
    static FRAME: AtomicU32 = AtomicU32::new(0);
    if !ENABLED || FRAME.fetch_add(1, Ordering::Relaxed) % SYNC_EVERY != 0 {
        return;
    }
    let placed = item_counts::at_clock(ctx, |seat| &seat.cooldowns, seconds_left);
    let wanted = item_counts::wanted(ctx, placed);
    let Ok(mut shaded) = SHADED.lock() else {
        return;
    };
    shaded.retain(|slot| {
        if wanted.iter().any(|(known, _)| known == slot) {
            return true;
        }
        ctx.ui_remove_node(&format!("{slot}.{SHADE}"));
        false
    });
    for (slot, text) in wanted {
        let number = format!("{slot}.{SHADE}.{NUMBER}");
        let there = if ctx.ui_exists(&number) {
            ctx.ui_text(&number).as_deref() == Some(text.as_str())
                || ctx.ui_set_text(&number, &text)
        } else {
            ctx.ui_spawn_source(&slot, &SHADE_SOURCE.replace("%TEXT%", &text))
        };
        if there && !shaded.contains(&slot) {
            shaded.push(slot);
        }
    }
}
