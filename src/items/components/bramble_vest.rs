//! Bramble Vest: the game's own item (key `black_knights_heavy_plate`), as this mod's.

use crate::config::ItemConfig;
use crate::{apply_config, is_enemy_champion, refresh_buff, ticks};
use mod_api_stable::*;

// The Grievous Wounds every 40% item puts up, under the one name so two of
// them (Bramble Vest and Thornmail, say) refresh rather than stack.
const GRIEVOUS_BUFF: &str = "40_percent_heal_cut";

#[derive(Clone, Debug)]
pub struct BrambleVest {
    price: usize,
    defence: i32,
    base_attack_damaged_reduce: usize,
    effect_heal_reduce: usize,
    effect_duration_seconds: f64,
}

impl Default for BrambleVest {
    fn default() -> Self {
        Self {
            price: 400,
            defence: 35,
            base_attack_damaged_reduce: 5,
            effect_heal_reduce: 40,
            effect_duration_seconds: 3.0,
        }
    }
}

impl BrambleVest {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(
            item,
            cfg,
            [
                price,
                defence,
                base_attack_damaged_reduce,
                effect_heal_reduce,
                effect_duration_seconds
            ]
        );
        item
    }
}

impl StableItem for BrambleVest {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "black_knights_heavy_plate".to_string()
    }

    fn icon(&self) -> String {
        "t3_2".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["gatekeepers_armor".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "eternal_iron_plate".to_string(),
            "randuins_omen".to_string(),
            "thornmail".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            defence: self.defence,
            base_attack_damaged_reduce: self.base_attack_damaged_reduce,
            ..Default::default()
        }
    }

    // Grievous Wounds: a champion's basic attack on the holder cuts the
    // attacker's healing. Basic attacks only, as Thornmail's.
    fn on_damaged(
        &mut self,
        ctx: &mut StableSim<'_>,
        _player: usize,
        entity: usize,
        attacker: usize,
        _damage: usize,
        _damage_type: DamageTypeV1,
        attack_type: AttackTypeV1,
        _is_crit: bool,
    ) {
        if attack_type != AttackTypeV1::BaseAttack || attacker == entity {
            return;
        }
        if ctx
            .get_entity(attacker)
            .is_none_or(|attacker_ref| !attacker_ref.is_alive() || attacker_ref.is_tower())
        {
            return;
        }
        if !is_enemy_champion(ctx, entity, attacker) {
            return;
        }
        refresh_buff(
            ctx,
            attacker,
            GRIEVOUS_BUFF,
            &BuffV1 {
                heal_reduce: self.effect_heal_reduce,
                ..BuffV1::timed(GRIEVOUS_BUFF, ticks(self.effect_duration_seconds))
            },
        );
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Defense, ItemTagV1::HealReduce]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Defense
    }
}
