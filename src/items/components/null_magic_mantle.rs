//! Null-Magic Mantle: the game's own item (key `mystic_cloak`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct NullMagicMantle {
    price: usize,
    magic_resistance: i32,
}

impl Default for NullMagicMantle {
    fn default() -> Self {
        Self {
            price: 250,
            magic_resistance: 30,
        }
    }
}

impl NullMagicMantle {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, magic_resistance]);
        item
    }
}

impl StableItem for NullMagicMantle {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "mystic_cloak".to_string()
    }

    fn icon(&self) -> String {
        "t1_3".to_string()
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
        vec!["night_hood".to_string()]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            magic_resistance: self.magic_resistance,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::MagicResistance]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::MagicResistance
    }
}
