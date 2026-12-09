//! Amplifying Tome: the game's own item (key `arcane_crystal`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct AmplifyingTome {
    price: usize,
    magic_power: i32,
}

impl Default for AmplifyingTome {
    fn default() -> Self {
        Self {
            price: 250,
            magic_power: 15,
        }
    }
}

impl AmplifyingTome {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, magic_power]);
        item
    }
}

impl StableItem for AmplifyingTome {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "arcane_crystal".to_string()
    }

    fn icon(&self) -> String {
        "t1_4".to_string()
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
        vec![
            "spirit_crystal".to_string(),
            "bandleglass_mirror".to_string(),
            "fated_ashes".to_string(),
            "oblivion_orb".to_string(),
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
