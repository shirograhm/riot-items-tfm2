//! Lost Chapter: the game's own item (key `staff_of_rapture`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct LostChapter {
    price: usize,
    magic_power: i32,
    skill_cooldown_mult: i32,
}

impl Default for LostChapter {
    fn default() -> Self {
        Self {
            price: 400,
            magic_power: 50,
            skill_cooldown_mult: 10,
        }
    }
}

impl LostChapter {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, magic_power, skill_cooldown_mult]);
        item
    }
}

impl StableItem for LostChapter {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "staff_of_rapture".to_string()
    }

    fn icon(&self) -> String {
        "t3_4".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["spirit_crystal".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "angels_fang".to_string(),
            "blackfire_torch".to_string(),
            "horizon_focus".to_string(),
            "malignance".to_string(),
            "morellonomicon".to_string(),
            "night_harvester".to_string(),
            "rite_of_ruin".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            magic_power: self.magic_power,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Ap, ItemTagV1::CooltimeReduce]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Magic
    }
}
