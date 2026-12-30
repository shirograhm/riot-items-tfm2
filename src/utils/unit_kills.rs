//! The units an item's carrier kills, other than champions.
//!
//! The host calls an item's `on_kill` for champion kills only, and the count
//! `JungleKills` reads says neither where a unit died nor covers minions, epic
//! monsters or summons. So an item that goes off on any kill notes each unit
//! its carrier hits ([`UnitKills::hit`], from `on_attack`), and its next
//! `update` takes the ones that are dead ([`UnitKills::take`]): that is within
//! a tick of the hit, so the hit is taken to be what killed them. A unit
//! somebody else finishes on that very tick is counted as well.

use mod_api_stable::{EntityKindV1, StableSim};

#[derive(Clone, Debug, Default)]
pub(crate) struct UnitKills {
    // The units hit since the last `update`, each with where it stood.
    hits: Vec<(usize, (u64, u64))>,
}

impl UnitKills {
    // Notes a hit on `target`, which must not have landed yet. Champions are
    // `on_kill`'s; towers and the nexus are no units.
    //
    // An item that deals damage in its own `update` notes it here first: the
    // damage comes back through `on_attack` while that `update` still runs, and
    // must find nothing left to change.
    pub(crate) fn hit(&mut self, ctx: &StableSim<'_>, target: usize) {
        if self.hits.iter().any(|&(noted, _)| noted == target) {
            return;
        }
        let Some(target_ref) = ctx.get_entity(target) else {
            return;
        };
        if !target_ref.is_alive()
            || target_ref.is_champion()
            || target_ref.is_tower()
            || target_ref.kind() == Some(EntityKindV1::Nexus)
        {
            return;
        }
        self.hits.push((target, target_ref.pos()));
    }

    // Where each unit killed since the last call died. Call once per `update`,
    // ahead of any damage the item deals there.
    pub(crate) fn take(&mut self, ctx: &StableSim<'_>) -> Vec<(u64, u64)> {
        std::mem::take(&mut self.hits)
            .into_iter()
            .filter(|&(unit, _)| {
                // Gone altogether, or a body not cleared away yet.
                ctx.get_entity(unit)
                    .is_none_or(|unit_ref| !unit_ref.is_alive() || unit_ref.hp().0 == 0)
            })
            .map(|(_, at)| at)
            .collect()
    }

    // For `on_spawn`: no `update` runs while the carrier is dead, and the ids
    // may be other units' by the time one does.
    pub(crate) fn clear(&mut self) {
        self.hits.clear();
    }
}
