//! Buffs an item has just put up, for the few ticks they cannot be seen.
//!
//! A buff does not show among an entity's buffs until about three ticks after
//! it was added, so an effect that is held back by `has_buff` alone goes off
//! again on every hit in between. [`BuffMarks`] remembers those ticks on the
//! item; past them the buff itself answers, which also carries a cooldown
//! across an upgrade, where the item starts over.

use mod_api_stable::{BuffV1, StableSim};

use crate::has_buff;

// How long a buff is taken to be up on the item's word alone. Well over the
// three ticks it takes to show, and under the shortest buff marked this way
// (Death's Dance's burn, twelve).
const UNSEEN_TICKS: usize = 10;

// The entities an item put its buff on lately, each with the tick it did. One
// item keeps one of these for one buff.
#[derive(Clone, Debug, Default)]
pub(crate) struct BuffMarks {
    marks: Vec<(usize, usize)>,
}

impl BuffMarks {
    // Whether the buff called `name` is on `entity`, seen or not yet.
    pub(crate) fn holds(&self, ctx: &StableSim<'_>, entity: usize, name: &str) -> bool {
        let now = ctx.tick();
        self.marks
            .iter()
            .any(|&(marked, at)| marked == entity && fresh(now, at))
            || ctx
                .get_entity(entity)
                .is_some_and(|entity_ref| has_buff(&entity_ref, name))
    }

    // Puts `buff` on `entity` and remembers it.
    pub(crate) fn add(&mut self, ctx: &mut StableSim<'_>, entity: usize, buff: &BuffV1) {
        let now = ctx.tick();
        self.marks
            .retain(|&(marked, at)| marked != entity && fresh(now, at));
        self.marks.push((entity, now));
        ctx.add_buff(entity, buff);
    }
}

// A mark from later than `now` is another run's, not this one's.
fn fresh(now: usize, at: usize) -> bool {
    now.checked_sub(at).is_some_and(|gone| gone < UNSEEN_TICKS)
}
