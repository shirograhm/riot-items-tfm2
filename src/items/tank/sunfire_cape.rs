//! Sunfire Cape: the game's own item (key `hourglass_of_eternity`) and its
//! Radiant (`giants_horn_shard`), as this mod's. Immolate burns from the item
//! itself on both tiers, as Bami's Cinder's does.

use crate::config::ItemConfig;
use crate::{
    apply_config, immolate_burn, immolate_wins, mark_immolate, percent_of, ItemMeta,
    TICKS_PER_SECOND,
};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct SunfireCape {
    meta: ItemMeta,
    icon: &'static str,
    price: usize,
    hp: i32,
    defence: i32,
    effect_bonus_flat_damage: usize,
    effect_caster_hp_percent_damage: f64,
    effect_max_distance: usize,
    effect_minion_bonus_percent: f64,
    // Non-vital stats (internals)
    // Ticks until the next second of Immolate lands on everyone in range.
    until_next_burn: usize,
}

impl SunfireCape {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "hourglass_of_eternity",
                &["ring_of_reincarnation", "bamis_cinder"],
                &["giants_horn_shard"],
            ),
            icon: "t4_5",
            price: 700,
            hp: 350,
            defence: 15,
            effect_bonus_flat_damage: 10,
            effect_caster_hp_percent_damage: 1.0,
            effect_max_distance: 30,
            effect_minion_bonus_percent: 150.0,
            // Non-vital stats (internals)
            until_next_burn: TICKS_PER_SECOND as usize,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("giants_horn_shard", &["hourglass_of_eternity"]),
            icon: "t5_5",
            price: 1000,
            hp: 500,
            defence: 25,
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
                hp,
                defence,
                effect_bonus_flat_damage,
                effect_caster_hp_percent_damage,
                effect_max_distance,
                effect_minion_bonus_percent
            ]
        );
        self
    }

    // Immolate's (flat damage, % of maximum health), for the
    // strongest-Immolate-wins check.
    pub(crate) fn immolate_numbers(&self) -> (usize, f64) {
        (self.effect_bonus_flat_damage, self.effect_caster_hp_percent_damage)
    }
}

impl Default for SunfireCape {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for SunfireCape {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        self.meta.key.to_string()
    }

    fn icon(&self) -> String {
        self.icon.to_string()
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
            hp: self.hp,
            defence: self.defence,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        self.until_next_burn = TICKS_PER_SECOND as usize;
        // Flames up from the first frame rather than the first burn.
        if let Some(champion) = ctx
            .get_player(player)
            .and_then(|p| p.champion())
            .map(|c| c.id())
        {
            mark_immolate(ctx, champion);
        }
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.until_next_burn = self.until_next_burn.saturating_sub(1);
        if self.until_next_burn > 0 {
            return;
        }
        self.until_next_burn = TICKS_PER_SECOND as usize;

        let Some((caster, caster_team, max_hp)) = ctx
            .get_player(player)
            .and_then(|player_ref| player_ref.champion())
            .filter(|champion| champion.is_alive())
            .map(|champion| (champion.id(), champion.team(), champion.hp().1))
        else {
            return;
        };
        // Another Immolate item held that burns harder burns instead.
        if !immolate_wins(ctx, player, self.meta.key, max_hp) {
            return;
        }

        mark_immolate(ctx, caster);
        let damage = self.effect_bonus_flat_damage
            + percent_of(max_hp, self.effect_caster_hp_percent_damage);
        let minion_damage = damage + percent_of(damage, self.effect_minion_bonus_percent);
        immolate_burn(
            ctx,
            caster,
            caster_team,
            self.effect_max_distance,
            damage,
            minion_damage,
        );
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Hp, ItemTagV1::Defense, ItemTagV1::DotDamage]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Hp
    }
}
