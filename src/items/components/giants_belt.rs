//! Giant's Belt: the game's own item (key `ring_of_reincarnation`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct GiantsBelt {
    price: usize,
    hp: i32,
}

impl Default for GiantsBelt {
    fn default() -> Self {
        Self {
            price: 400,
            hp: 300,
        }
    }
}

impl GiantsBelt {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, hp]);
        item
    }
}

impl StableItem for GiantsBelt {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "ring_of_reincarnation".to_string()
    }

    fn icon(&self) -> String {
        "t3_5".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["hardened_heart".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "hourglass_of_eternity".to_string(),
            "atmas_reckoning".to_string(),
            "experimental_hexplate".to_string(),
            "heartsteel".to_string(),
            "protectors_vow".to_string(),
            "randuins_omen".to_string(),
            "unending_despair".to_string(),
            "warmogs_armor".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            hp: self.hp,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Hp]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Hp
    }
}
