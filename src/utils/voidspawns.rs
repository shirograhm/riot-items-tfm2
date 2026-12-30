//! Zz'Rot Portal's Voidspawns: where they go and how they waste away.
//!
//! The engine's own summon hunts whatever enemy is nearest and stands at full
//! health until its time is up. Run from the match hook
//! ([`crate::hooks::match_hook::MatchHooks`]), since an item's `update` does
//! not run while its carrier is dead and the Voidspawns outlive them. All that
//! is known of a Voidspawn is kept on the unit itself: the taunt that sends it
//! at a structure, and the two marks [`mark`] leaves on it.

use mod_api_stable::{BuffV1, CcKindV1, CcV1, EntityKindV1, StableEntity, StableSim};

use crate::{has_buff, VOIDSPAWN_UNIT};

// Up while a Voidspawn is at its full strength.
const PRIME_BUFF: &str = "riot_voidspawn_prime";
// Up for its whole life, so what is left of it once the other is gone is what
// is left of the decay.
const LIFE_BUFF: &str = "riot_voidspawn_life";
// The ticks between two looks at the Voidspawns, each taking its share of the
// decay.
const STEP_TICKS: usize = 6;
// Longer than any Voidspawn lives.
const TAUNT_TICKS: u64 = 60 * 60 * 60;

struct Structure {
    id: usize,
    team: usize,
    pos: (u64, u64),
}

fn is_voidspawn(entity: &StableEntity<'_, '_>) -> bool {
    entity.kind() == Some(EntityKindV1::Summon)
        && entity.is_alive()
        && entity.name().as_deref() == Some(VOIDSPAWN_UNIT)
}

// Notes on the Voidspawn `unit` that it lives `prime` ticks at full strength
// and wastes away over the `decay` after them. Entity ids are reused, so
// anything else that has the id is left alone.
pub(crate) fn mark(sim: &mut StableSim<'_>, unit: usize, prime: usize, decay: usize) {
    if decay == 0 || !sim.get_entity(unit).is_some_and(|unit| is_voidspawn(&unit)) {
        return;
    }
    if prime > 0 {
        sim.add_buff(unit, &BuffV1::timed(PRIME_BUFF, prime));
    }
    sim.add_buff(unit, &BuffV1::timed(LIFE_BUFF, prime + decay));
}

// The health `unit` is down to after this step, if it is wasting away: an even
// share of what it has left, so it ends with its life whatever it was hit for.
// The last point goes with the unit's own time.
fn decayed_hp(unit: &StableEntity<'_, '_>) -> Option<usize> {
    if has_buff(unit, PRIME_BUFF) {
        return None;
    }
    let left = (0..unit.buff_count())
        .filter_map(|index| unit.buff_at(index))
        .find(|buff| buff.name() == LIFE_BUFF)?
        .duration_tick
        .max(1);
    let hp = unit.hp().0 as f64;
    let kept = left.saturating_sub(STEP_TICKS) as f64 / left as f64;
    Some(((hp * kept).round() as usize).max(1))
}

// Sends every Voidspawn at the nearest enemy structure, on to the next once
// that falls, and takes this step's decay. Call once per match tick.
pub(crate) fn on_match_tick(sim: &mut StableSim<'_>) {
    if sim.tick() % STEP_TICKS != 0 {
        return;
    }
    let voidspawns: Vec<usize> = (0..sim.entity_count())
        .filter_map(|index| sim.entity_at(index))
        .filter(is_voidspawn)
        .map(|unit| unit.id())
        .collect();
    if voidspawns.is_empty() {
        return;
    }
    // The turrets and the nexus that can be attacked: one behind a standing
    // turret is not targetable until that falls.
    let structures: Vec<Structure> = (0..sim.entity_count())
        .filter_map(|index| sim.entity_at(index))
        .filter(|entity| {
            (entity.is_tower() || entity.kind() == Some(EntityKindV1::Nexus))
                && entity.is_alive()
                && entity.is_targetable()
        })
        .map(|entity| Structure {
            id: entity.id(),
            team: entity.team(),
            pos: entity.pos(),
        })
        .collect();

    for id in voidspawns {
        let Some(unit) = sim.get_entity(id) else {
            continue;
        };
        let (team, pos) = (unit.team(), unit.pos());
        let hp = decayed_hp(&unit);
        let taunts: Vec<usize> = (0..unit.cc_count())
            .filter_map(|index| unit.cc_at(index))
            .filter(|cc| cc.kind == CcKindV1::Taunt.code())
            .map(|cc| cc.target)
            .collect();

        if let Some(hp) = hp {
            sim.entity_set_hp(id, hp);
        }
        let enemies = structures.iter().filter(|structure| structure.team != team);
        if enemies
            .clone()
            .any(|structure| taunts.contains(&structure.id))
        {
            continue;
        }
        // The engine follows the oldest taunt, so one onto a fallen structure
        // has to go before the next is put on.
        if !taunts.is_empty() {
            sim.entity_clear_cc(id);
        }
        let nearest = enemies.min_by_key(|structure| {
            let dx = u128::from(structure.pos.0.abs_diff(pos.0));
            let dy = u128::from(structure.pos.1.abs_diff(pos.1));
            dx * dx + dy * dy
        });
        if let Some(structure) = nearest {
            let taunt = CcV1 {
                target: structure.id,
                ..CcV1::of_kind(CcKindV1::Taunt, TAUNT_TICKS)
            };
            sim.apply_cc(id, &taunt);
        }
    }
}
