//! Dragon's Claw: the game's own item (key `souls_edge`) and its Radiant
//! (`veil_of_annihilation`), as this mod's.

use crate::config::ItemConfig;
use crate::{apply_config, ItemMeta};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct DragonsClaw {
    meta: ItemMeta,
    icon: &'static str,
    price: usize,
    hp: i32,
    magic_resistance: i32,
    toughness: usize,
    skill_damaged_reduce: usize,
}

impl DragonsClaw {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base("souls_edge", &["dusk_raven"], &["veil_of_annihilation"]),
            icon: "t4_3",
            price: 700,
            hp: 250,
            magic_resistance: 75,
            toughness: 15,
            skill_damaged_reduce: 8,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("veil_of_annihilation", &["souls_edge"]),
            icon: "t5_3",
            price: 1000,
            hp: 300,
            magic_resistance: 100,
            toughness: 25,
            skill_damaged_reduce: 10,
        }
    }

    pub fn with_config(cfg: &ItemConfig) -> Self {
        Self::base().configured(cfg)
    }

    pub fn radiant_with_config(cfg: &ItemConfig) -> Self {
        Self::radiant().configured(cfg)
    }

    fn configured(mut self, cfg: &ItemConfig) -> Self {
        apply_config!(self, cfg, [price, hp, magic_resistance, toughness, skill_damaged_reduce]);
        self
    }
}

impl Default for DragonsClaw {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for DragonsClaw {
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
            magic_resistance: self.magic_resistance,
            toughness: self.toughness,
            skill_damaged_reduce: self.skill_damaged_reduce,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        let mut tags = vec![ItemTagV1::MagicResistance];
        if self.meta.tier == 4 {
            tags.push(ItemTagV1::Toughness);
        }
        tags
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::MagicResistance
    }
}
