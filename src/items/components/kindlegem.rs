//! Kindlegem: the game's own item (key `hardened_heart`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct Kindlegem {
    price: usize,
    hp: i32,
}

impl Default for Kindlegem {
    fn default() -> Self {
        Self {
            price: 250,
            hp: 200,
        }
    }
}

impl Kindlegem {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, hp]);
        item
    }
}

impl StableItem for Kindlegem {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "hardened_heart".to_string()
    }

    fn icon(&self) -> String {
        "t2_5".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        1
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["vital_orb".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "ring_of_reincarnation".to_string(),
            "bamis_cinder".to_string(),
            "catalyst_of_aeons".to_string(),
            "haunting_guise".to_string(),
            "phage".to_string(),
            "winged_moonplate".to_string(),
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
