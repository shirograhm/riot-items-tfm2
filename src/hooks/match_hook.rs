//! The match hook: what runs once per match tick rather than per item. Heal
//! and Shield Power, the build panels, the balance patches, Shared Riches
//! (which an item's own `update` cannot pay to a dead carrier), Zz'Rot
//! Portal's Voidspawns and the end-of-match item capture.

use mod_api_stable::*;

pub(crate) struct MatchHooks {
    pub(crate) riches: crate::SharedRiches,
}

impl StableMatchHook for MatchHooks {
    fn on_match_start(&self, sim: &mut StableSim<'_>) {
        crate::heal_shield_power::on_match_start(sim);
        crate::item_stats::sim::EndOfMatchItems.on_match_start(sim);
    }

    fn on_match_tick(&self, sim: &mut StableSim<'_>, rng_seed: u64) {
        use crate::perf::{self, Section};
        crate::heal_shield_power::on_match_tick(sim);
        crate::match_builds::on_match_tick(sim);
        crate::item_spend::on_match_tick(sim);
        crate::item_counts::on_match_tick(sim);
        if perf::ENABLED {
            perf::sim_tick(sim.seed(), sim.tick(), sim.is_end());
        }
        let _probe = perf::Probe::sim(Section::MatchTick);
        crate::patches::on_match_tick(sim);
        if !sim.is_end() {
            perf::time(Section::MatchRiches, || self.riches.pay(sim));
            crate::voidspawns::on_match_tick(sim);
        }
        perf::time(Section::MatchCapture, || {
            crate::item_stats::sim::EndOfMatchItems.on_match_tick(sim, rng_seed)
        });
    }
}
