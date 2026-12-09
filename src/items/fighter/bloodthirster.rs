//! Bloodthirster: the game's own item (key `conquerors_greatsword`) and its
//! Radiant (`warlords_final_judgement`), as this mod's.

use crate::config::ItemConfig;
use crate::{apply_config, ItemMeta};
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct Bloodthirster {
    meta: ItemMeta,
    icon: &'static str,
    price: usize,
    attack: i32,
    vamp: i32,
    defence_penetration: usize,
}

impl Bloodthirster {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "conquerors_greatsword",
                &["ruinous_blade"],
                &["warlords_final_judgement"],
            ),
            icon: "t4_0",
            price: 700,
            attack: 40,
            vamp: 10,
            defence_penetration: 0,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("warlords_final_judgement", &["conquerors_greatsword"]),
            icon: "t5_0",
            price: 1000,
            attack: 50,
            vamp: 15,
            defence_penetration: 20,
        }
    }

    pub fn with_config(cfg: &ItemConfig) -> Self {
        Self::base().configured(cfg)
    }

    pub fn radiant_with_config(cfg: &ItemConfig) -> Self {
        Self::radiant().configured(cfg)
    }

    fn configured(mut self, cfg: &ItemConfig) -> Self {
        apply_config!(self, cfg, [price, attack, vamp, defence_penetration]);
        self
    }
}

impl Default for Bloodthirster {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for Bloodthirster {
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
            attack: self.attack,
            vamp: self.vamp,
            defence_penetration: self.defence_penetration,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        let mut tags = vec![ItemTagV1::Ad, ItemTagV1::Vamp];
        if self.meta.tier == 4 {
            tags.push(ItemTagV1::DefensePenetration);
        }
        tags
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
