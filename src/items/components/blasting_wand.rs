//! Blasting Wand: the game's own item (key `spirit_crystal`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct BlastingWand {
    price: usize,
    magic_power: i32,
}

impl Default for BlastingWand {
    fn default() -> Self {
        Self {
            price: 250,
            magic_power: 30,
        }
    }
}

impl BlastingWand {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, magic_power]);
        item
    }
}

impl StableItem for BlastingWand {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "spirit_crystal".to_string()
    }

    fn icon(&self) -> String {
        "t2_4".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        1
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["arcane_crystal".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "staff_of_rapture".to_string(),
            "blighting_jewel".to_string(),
            "catalyst_of_aeons".to_string(),
            "hextech_alternator".to_string(),
            "needlessly_large_rod".to_string(),
            "seekers_armguard".to_string(),
            "verdant_barrier".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            magic_power: self.magic_power,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Ap]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Magic
    }
}
