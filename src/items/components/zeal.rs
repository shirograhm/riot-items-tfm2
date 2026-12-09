//! Zeal: the game's own item (key `twin_stormblade`), as this mod's.

use crate::apply_config;
use crate::config::ItemConfig;
use mod_api_stable::*;

#[derive(Clone, Debug)]
pub struct Zeal {
    price: usize,
    attack_speed_mult: i32,
    crit_chance: i32,
}

impl Default for Zeal {
    fn default() -> Self {
        Self {
            price: 400,
            attack_speed_mult: 25,
            crit_chance: 10,
        }
    }
}

impl Zeal {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(item, cfg, [price, attack_speed_mult, crit_chance]);
        item
    }
}

impl StableItem for Zeal {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "twin_stormblade".to_string()
    }

    fn icon(&self) -> String {
        "t3_1".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["wind_dagger".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "thunderclaw".to_string(),
            "fiendhunter_bolts".to_string(),
            "navori_flickerblade".to_string(),
            "rapid_firecannon".to_string(),
            "runaans_hurricane".to_string(),
            "terminus".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            attack_speed_mult: self.attack_speed_mult,
            crit_chance: self.crit_chance,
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
