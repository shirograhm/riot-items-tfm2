//! Vampiric Scepter: the game's own item (key `ruinous_blade`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct VampiricScepter {
    price: usize,
    attack: i32,
    vamp: i32,
}

impl Default for VampiricScepter {
    fn default() -> Self {
        Self {
            price: 400,
            attack: 25,
            vamp: 5,
        }
    }
}

impl VampiricScepter {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, attack, vamp]);
        item
    }
}

impl StableItem for VampiricScepter {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "ruinous_blade".to_string()
    }

    fn icon(&self) -> String {
        "t3_0".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["soldiers_longsword".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "conquerors_greatsword".to_string(),
            "blade_of_the_ruined_king".to_string(),
            "endless_hunger".to_string(),
            "hextech_gunblade".to_string(),
            "mercurial_scimitar".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            attack: self.attack,
            vamp: self.vamp,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Ad, ItemTagV1::Vamp]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
