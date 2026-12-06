//! Phantom Dancer: the game's own item (key `thunderclaw`) and its Radiant
//! (`storm_sovereign`), as this mod's.

use crate::config::ItemConfig;
use crate::{apply_config, ItemMeta};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct PhantomDancer {
    meta: ItemMeta,
    icon: &'static str,
    price: usize,
    attack_speed_mult: i32,
    crit_chance: i32,
    move_speed_mult: i32,
}

impl PhantomDancer {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base("thunderclaw", &["twin_stormblade"], &["storm_sovereign"]),
            icon: "t4_1",
            price: 700,
            attack_speed_mult: 40,
            crit_chance: 20,
            move_speed_mult: 5,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("storm_sovereign", &["thunderclaw"]),
            icon: "t5_1",
            price: 1000,
            attack_speed_mult: 55,
            crit_chance: 25,
            move_speed_mult: 10,
        }
    }

    pub fn with_config(cfg: &ItemConfig) -> Self {
        Self::base().configured(cfg)
    }

    pub fn radiant_with_config(cfg: &ItemConfig) -> Self {
        Self::radiant().configured(cfg)
    }

    fn configured(mut self, cfg: &ItemConfig) -> Self {
        apply_config!(self, cfg, [price, attack_speed_mult, crit_chance, move_speed_mult]);
        self
    }
}

impl Default for PhantomDancer {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for PhantomDancer {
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
            attack_speed_mult: self.attack_speed_mult,
            crit_chance: self.crit_chance,
            move_speed_mult: self.move_speed_mult,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        let mut tags = vec![ItemTagV1::AttackSpeed];
        if self.meta.tier == 4 {
            tags.push(ItemTagV1::MoveSpeed);
        }
        tags
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::AttackSpeed
    }
}
