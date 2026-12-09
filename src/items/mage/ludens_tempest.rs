//! Luden's Tempest: the game's own item (key `angels_fang`) and its Radiant
//! (`prophet_of_the_abyss`), as this mod's.

use crate::config::ItemConfig;
use crate::{apply_config, ItemMeta};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct LudensTempest {
    meta: ItemMeta,
    icon: &'static str,
    price: usize,
    magic_power: i32,
    skill_cooldown_mult: i32,
    magic_resistance_penetration: usize,
}

impl LudensTempest {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base("angels_fang", &["staff_of_rapture"], &["prophet_of_the_abyss"]),
            icon: "t4_4",
            price: 700,
            magic_power: 75,
            skill_cooldown_mult: 10,
            magic_resistance_penetration: 0,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("prophet_of_the_abyss", &["angels_fang"]),
            icon: "t5_4",
            price: 1000,
            magic_power: 100,
            skill_cooldown_mult: 15,
            magic_resistance_penetration: 15,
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
                skill_cooldown_mult,
                magic_resistance_penetration
            ]
        );
        self
    }
}

impl Default for LudensTempest {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for LudensTempest {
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
            magic_power: self.magic_power,
            skill_cooldown_mult: self.skill_cooldown_mult,
            magic_resistance_penetration: self.magic_resistance_penetration,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        let mut tags = vec![ItemTagV1::Ap, ItemTagV1::CooltimeReduce];
        if self.meta.tier == 4 {
            tags.push(ItemTagV1::MrPenetration);
        }
        tags
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Magic
    }
}
