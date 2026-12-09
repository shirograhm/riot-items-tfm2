//! Shield of Molten Stone: the game's own item (key `eternal_iron_plate`) and
//! its Radiant (`impregnable_fortress`), as this mod's. Immovable as the
//! Earth's % armor is `effect_defence_mult`, given as the stat block's
//! `defence_mult` (as Rabadon's Deathcap gives Opus).

use crate::config::ItemConfig;
use crate::{apply_config, ItemMeta};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct ShieldOfMoltenStone {
    meta: ItemMeta,
    icon: &'static str,
    price: usize,
    defence: i32,
    hp: i32,
    base_attack_damaged_reduce: usize,
    effect_defence_mult: i32,
}

impl ShieldOfMoltenStone {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "eternal_iron_plate",
                &["black_knights_heavy_plate"],
                &["impregnable_fortress"],
            ),
            icon: "t4_2",
            price: 700,
            defence: 45,
            hp: 150,
            base_attack_damaged_reduce: 8,
            effect_defence_mult: 20,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("impregnable_fortress", &["eternal_iron_plate"]),
            icon: "t5_2",
            price: 1000,
            defence: 65,
            hp: 250,
            base_attack_damaged_reduce: 12,
            effect_defence_mult: 20,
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
            [price, defence, hp, base_attack_damaged_reduce, effect_defence_mult]
        );
        self
    }
}

impl Default for ShieldOfMoltenStone {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for ShieldOfMoltenStone {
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
            defence: self.defence,
            hp: self.hp,
            base_attack_damaged_reduce: self.base_attack_damaged_reduce,
            defence_mult: self.effect_defence_mult,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Defense]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Defense
    }
}
