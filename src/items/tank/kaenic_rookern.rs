use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{apply_config, heal_shield_power, item_cooldowns, percent_of, ticks, ItemMeta};

// Magebane: Taking magic damage after taking none for 15 seconds grants a
// shield for 5 seconds that absorbs damage equal to 15% of your maximum health.
//
// League's shield goes up on its own once the 15 seconds are over, lasts until
// it is broken, and only absorbs magic damage. The API has one kind of shield
// and every shield runs out, so here it goes up on the magic hit that would
// have met it, and takes any damage.
#[derive(Clone, Debug)]
pub struct KaenicRookern {
    meta: ItemMeta,
    price: usize,
    hp: i32,
    magic_resistance: i32,
    hp_regen: i32,
    effect_caster_hp_percent_shield: f64,
    effect_shield_seconds: f64,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    // Ticks without magic damage still needed before the next shield.
    magebane_cooldown: usize,
}

impl KaenicRookern {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "kaenic_rookern",
                &["dusk_raven"],
                &["radiant_kaenic_rookern"],
            ),
            price: 700,
            hp: 250,
            magic_resistance: 60,
            hp_regen: 4,
            effect_caster_hp_percent_shield: 15.0,
            effect_shield_seconds: 5.0,
            effect_cooldown_seconds: 15.0,
            // Non-vital stats (internals)
            magebane_cooldown: 0,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_kaenic_rookern", &["kaenic_rookern"]),
            price: 950,
            hp: 400,
            magic_resistance: 90,
            hp_regen: 6,
            // Magebane itself is unchanged: Radiant buys the stat line only.
            ..Self::base()
        }
    }

    pub fn with_config(cfg: &ItemConfig) -> Self {
        Self::base().configured(cfg)
    }

    pub fn radiant_with_config(cfg: &ItemConfig) -> Self {
        Self::radiant().configured(cfg)
    }

    fn configured(mut self, cfg: &ItemConfig) -> Self {
        apply_config!(
            self,
            cfg,
            [
                price,
                hp,
                magic_resistance,
                hp_regen,
                effect_caster_hp_percent_shield,
                effect_shield_seconds,
                effect_cooldown_seconds
            ]
        );
        self
    }
}

impl Default for KaenicRookern {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for KaenicRookern {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        self.meta.key.to_string()
    }

    fn icon(&self) -> String {
        self.meta.key.to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        self.meta.tier
    }

    fn previous_tier(&self) -> Vec<String> {
        self.meta.previous_tier()
    }

    fn next_tier(&self) -> Vec<String> {
        self.meta.next_tier()
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            hp: self.hp,
            magic_resistance: self.magic_resistance,
            hp_regen: self.hp_regen,
            ..Default::default()
        }
    }

    // A respawned carrier has taken no magic damage in this life.
    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.magebane_cooldown = 0;
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.magebane_cooldown = self.magebane_cooldown.saturating_sub(1);
        item_cooldowns::note(ctx, player, self.meta.key, || self.magebane_cooldown);
    }

    // The hit is resolved before this runs, so the shield covers what comes
    // after it. Every magic hit starts the wait over, shielded or not, so one
    // long fight raises the shield once.
    fn on_damaged(
        &mut self,
        ctx: &mut StableSim<'_>,
        _player: usize,
        entity: usize,
        _attacker: usize,
        damage: usize,
        damage_type: DamageTypeV1,
        _attack_type: AttackTypeV1,
        _is_crit: bool,
    ) {
        if damage == 0 || damage_type != DamageTypeV1::Ap {
            return;
        }
        let ready = self.magebane_cooldown == 0;
        self.magebane_cooldown = ticks(self.effect_cooldown_seconds);
        if !ready {
            return;
        }
        let Some(entity_ref) = ctx.get_entity(entity) else {
            return;
        };
        if !entity_ref.is_alive() {
            return;
        }
        let shield = percent_of(entity_ref.hp().1, self.effect_caster_hp_percent_shield);
        if shield == 0 {
            return;
        }
        // The carrier's own shield takes its Heal and Shield Power: the API's
        // shields pass by the engine's add-shield, where it is applied.
        let shield = heal_shield_power::raised(shield, heal_shield_power::of(ctx, entity));
        ctx.entity_add_shield(entity, shield, ticks(self.effect_shield_seconds));
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Hp, ItemTagV1::MagicResistance, ItemTagV1::Shield]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::MagicResistance
    }
}
