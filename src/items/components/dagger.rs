//! Dagger: the game's own item (key `dagger`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct Dagger {
    price: usize,
    attack_speed_mult: i32,
}

impl Default for Dagger {
    fn default() -> Self {
        Self {
            price: 250,
            attack_speed_mult: 8,
        }
    }
}

impl Dagger {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, attack_speed_mult]);
        item
    }
}

impl StableItem for Dagger {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "dagger".to_string()
    }

    fn icon(&self) -> String {
        "t1_1".to_string()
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
        vec!["wind_dagger".to_string(), "sheen".to_string()]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            attack_speed_mult: self.attack_speed_mult,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::AttackSpeed]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::AttackSpeed
    }
}
