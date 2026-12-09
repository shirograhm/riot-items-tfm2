//! Negatron Cloak: the game's own item (key `night_hood`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct NegatronCloak {
    price: usize,
    hp: i32,
    magic_resistance: i32,
}

impl Default for NegatronCloak {
    fn default() -> Self {
        Self {
            price: 250,
            hp: 100,
            magic_resistance: 30,
        }
    }
}

impl NegatronCloak {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, hp, magic_resistance]);
        item
    }
}

impl StableItem for NegatronCloak {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "night_hood".to_string()
    }

    fn icon(&self) -> String {
        "t2_3".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        1
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["mystic_cloak".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec!["dusk_raven".to_string(), "aegis_of_the_legion".to_string()]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            hp: self.hp,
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
