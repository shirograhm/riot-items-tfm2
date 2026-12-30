//! Spectre's Cowl: the game's own item (key `dusk_raven`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct SpectresCowl {
    price: usize,
    hp: i32,
    magic_resistance: i32,
    skill_damaged_reduce: usize,
}

impl Default for SpectresCowl {
    fn default() -> Self {
        Self {
            price: 400,
            hp: 150,
            magic_resistance: 50,
            skill_damaged_reduce: 4,
        }
    }
}

impl SpectresCowl {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, hp, magic_resistance, skill_damaged_reduce]);
        item
    }
}

impl StableItem for SpectresCowl {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "dusk_raven".to_string()
    }

    fn icon(&self) -> String {
        "t3_3".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["night_hood".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "souls_edge".to_string(),
            "abyssal_mask".to_string(),
            "cloak_of_starry_night".to_string(),
            "hollow_radiance".to_string(),
            "kaenic_rookern".to_string(),
            "spirit_visage".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            hp: self.hp,
            magic_resistance: self.magic_resistance,
            skill_damaged_reduce: self.skill_damaged_reduce,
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
