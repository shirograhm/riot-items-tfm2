//! Recurve Bow: the game's own item (key `wind_dagger`), as this mod's.

use crate::config::ItemConfig;
use crate::{apply_config, ProcQueue};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct RecurveBow {
    price: usize,
    attack_speed_mult: i32,
    effect_bonus_flat_damage: usize,
    // Non-vital stats (internals)
    procs: ProcQueue,
}

impl Default for RecurveBow {
    fn default() -> Self {
        Self {
            price: 250,
            attack_speed_mult: 15,
            effect_bonus_flat_damage: 15,
            // Non-vital stats (internals)
            procs: ProcQueue::new(),
        }
    }
}

impl RecurveBow {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, attack_speed_mult, effect_bonus_flat_damage]);
        item
    }
}

impl StableItem for RecurveBow {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "wind_dagger".to_string()
    }

    fn icon(&self) -> String {
        "t2_1".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        1
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["dagger".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "twin_stormblade".to_string(),
            "hearthbound_axe".to_string(),
            "scouts_slingshot".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            attack_speed_mult: self.attack_speed_mult,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.procs.clear();
    }

    // Sting.
    fn on_attack(
        &mut self,
        ctx: &mut StableSim<'_>,
        _caster: usize,
        target: usize,
        damage: &mut usize,
        damage_type: DamageTypeV1,
        attack_type: AttackTypeV1,
        is_crit: bool,
    ) {
        if attack_type != AttackTypeV1::BaseAttack
            || ctx.get_entity(target).is_none_or(|target_ref| target_ref.is_tower())
        {
            return;
        }
        self.procs.on_hit_physical(
            ctx,
            target,
            damage,
            damage_type,
            is_crit,
            self.effect_bonus_flat_damage,
        );
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.procs.update(ctx, player);
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::AttackSpeed]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::AttackSpeed
    }
}
