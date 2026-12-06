//! Pickaxe: the game's own item (key `soldiers_longsword`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct Pickaxe {
    price: usize,
    attack: i32,
}

impl Default for Pickaxe {
    fn default() -> Self {
        Self {
            price: 250,
            attack: 20,
        }
    }
}

impl Pickaxe {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, attack]);
        item
    }
}

impl StableItem for Pickaxe {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "soldiers_longsword".to_string()
    }

    fn icon(&self) -> String {
        "t2_0".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        1
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["ironsword".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "ruinous_blade".to_string(),
            "bf_sword".to_string(),
            "caulfields_warhammer".to_string(),
            "hearthbound_axe".to_string(),
            "last_whisper".to_string(),
            "noonquiver".to_string(),
            "phage".to_string(),
            "serrated_dirk".to_string(),
            "steel_sigil".to_string(),
            "tiamat".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            attack: self.attack,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Ad]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
