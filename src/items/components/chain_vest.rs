//! Chain Vest: the game's own item (key `gatekeepers_armor`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct ChainVest {
    price: usize,
    defence: i32,
}

impl Default for ChainVest {
    fn default() -> Self {
        Self {
            price: 250,
            defence: 20,
        }
    }
}

impl ChainVest {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, defence]);
        item
    }
}

impl StableItem for ChainVest {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "gatekeepers_armor".to_string()
    }

    fn icon(&self) -> String {
        "t2_2".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        1
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["steel_armor".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "black_knights_heavy_plate".to_string(),
            "aegis_of_the_legion".to_string(),
            "glacial_buckler".to_string(),
            "seekers_armguard".to_string(),
        ]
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
