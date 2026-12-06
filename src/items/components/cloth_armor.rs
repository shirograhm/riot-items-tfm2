//! Cloth Armor: the game's own item (key `steel_armor`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct ClothArmor {
    price: usize,
    defence: i32,
}

impl Default for ClothArmor {
    fn default() -> Self {
        Self {
            price: 250,
            defence: 10,
        }
    }
}

impl ClothArmor {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, defence]);
        item
    }
}

impl StableItem for ClothArmor {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "steel_armor".to_string()
    }

    fn icon(&self) -> String {
        "t1_2".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        0
    }

    fn previous_tier(&self) -> Vec<String> {
        vec![]
    }

    fn next_tier(&self) -> Vec<String> {
        vec!["gatekeepers_armor".to_string()]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            defence: self.defence,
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
