use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{apply_config, item_cooldowns, percent_of, sized_range, ticks, Elapsed, ItemMeta};

// Life From Death: a takedown on an enemy champion heals the carrier and every
// allied champion near them. In League the nova opens where the enemy died; an
// assist is not told who that was, so here it opens on the carrier.
#[derive(Clone, Debug)]
pub struct Cryptbloom {
    meta: ItemMeta,
    price: usize,
    magic_power: i32,
    magic_resistance_penetration: usize,
    skill_cooldown_mult: i32,
    effect_bonus_flat_heal: i32,
    effect_ap_percent_heal: f64,
    effect_max_distance: usize,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    nova_cooldown: usize,
    clock: Elapsed,
}

impl Cryptbloom {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base("cryptbloom", &["blighting_jewel"], &["radiant_cryptbloom"]),
            price: 750,
            magic_power: 45,
            magic_resistance_penetration: 20,
            skill_cooldown_mult: 10,
            effect_bonus_flat_heal: 100,
            effect_ap_percent_heal: 20.0,
            effect_max_distance: 100,
            effect_cooldown_seconds: 60.0,
            // Non-vital stats (internals)
            nova_cooldown: 0,
            clock: Elapsed::default(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_cryptbloom", &["cryptbloom"]),
            price: 1100,
            magic_power: 75,
            magic_resistance_penetration: 30,
            skill_cooldown_mult: 15,
            ..Self::base()
        }
    }

    pub fn with_config(cfg: &ItemConfig) -> Self {
        Self::base().configured(cfg)
    }

    pub fn radiant_with_config(cfg: &ItemConfig) -> Self {
        Self::radiant().configured(cfg)
    }

    fn configured(mut self, cfg: &ItemConfig) -> Self {
        apply_config!(
            self,
            cfg,
            [
                price,
                magic_power,
                magic_resistance_penetration,
                skill_cooldown_mult,
                effect_bonus_flat_heal,
                effect_ap_percent_heal,
                effect_max_distance,
                effect_cooldown_seconds
            ]
        );
        self
    }

    fn nova(&mut self, ctx: &mut StableSim<'_>, caster: usize) {
        if self.nova_cooldown > 0 {
            return;
        }
        let Some((team, magic_power)) = ctx
            .get_entity(caster)
            .filter(|caster_ref| caster_ref.is_alive())
            .map(|caster_ref| (caster_ref.team(), caster_ref.stat().magic_power))
        else {
            return;
        };
        let heal = self.effect_bonus_flat_heal.max(0) as usize
            + percent_of(magic_power, self.effect_ap_percent_heal);
        if heal == 0 {
            return;
        }
        let reach = sized_range(ctx, caster, self.effect_max_distance);
        let reach_sq = reach * reach;
        let healed: Vec<usize> = (0..ctx.champion_count())
            .map(|index| ctx.champion_id_at(index))
            .filter(|&id| {
                ctx.get_entity(id)
                    .is_some_and(|ally_ref| ally_ref.is_alive() && ally_ref.team() == team)
            })
            .filter(|&id| id == caster || ctx.distance_sq(caster, id) <= reach_sq)
            .collect();
        for id in healed {
            ctx.heal(caster, id, heal);
        }
        self.nova_cooldown = ticks(self.effect_cooldown_seconds);
    }
}

impl Default for Cryptbloom {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for Cryptbloom {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        self.meta.key.to_string()
    }

    fn icon(&self) -> String {
        self.meta.key.to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        self.meta.tier
    }

    fn previous_tier(&self) -> Vec<String> {
        self.meta.previous_tier()
    }

    fn next_tier(&self) -> Vec<String> {
        self.meta.next_tier()
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            magic_power: self.magic_power,
            magic_resistance_penetration: self.magic_resistance_penetration,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    fn on_kill(
        &mut self,
        ctx: &mut StableSim<'_>,
        _rng_seed: u64,
        _player: usize,
        entity: usize,
        victim: usize,
    ) {
        if ctx.get_entity(victim).is_some_and(|v| v.is_champion()) {
            self.nova(ctx, entity);
        }
    }

    fn on_assist(&mut self, ctx: &mut StableSim<'_>, _player: usize, entity: usize) {
        self.nova(ctx, entity);
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        // By the time gone by, not by one, so the cooldown runs through a death.
        let gone = self.clock.since_last(ctx);
        self.nova_cooldown = self.nova_cooldown.saturating_sub(gone);
        item_cooldowns::note_lasting(ctx, player, self.meta.key, || self.nova_cooldown);
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Ap,
            ItemTagV1::MrPenetration,
            ItemTagV1::CooltimeReduce,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Magic
    }
}
