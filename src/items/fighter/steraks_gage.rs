use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{
    apply_config, heal_shield_power, item_cooldowns, percent_of, ticks, BuffMarks, ItemMeta,
    Lifeline,
};

// Lifeline: If you would take damage below 30% of your maximum health, you
// first gain a shield that absorbs damage equal to 45% of your maximum health
// for 4 seconds (90 second cooldown).
//
// While it is up the carrier shows Lifeline's bubble ([`crate::Lifeline`]),
// shared with Immortal Shieldbow.
#[derive(Clone, Debug)]
pub struct SteraksGage {
    meta: ItemMeta,
    cooldown_buff: &'static str,
    price: usize,
    attack: i32,
    hp: i32,
    toughness: usize,
    effect_hp_percent_threshold: f64,
    effect_caster_hp_percent_shield: f64,
    effect_shield_seconds: f64,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    cooldown: BuffMarks,
    lifeline: Lifeline,
}

impl SteraksGage {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base("steraks_gage", &["phage"], &["radiant_steraks_gage"]),
            cooldown_buff: "steraks_gage_cooldown_buff",
            price: 700,
            attack: 20,
            hp: 300,
            toughness: 15,
            effect_hp_percent_threshold: 30.0,
            effect_caster_hp_percent_shield: 45.0,
            effect_shield_seconds: 4.0,
            effect_cooldown_seconds: 90.0,
            // Non-vital stats (internals)
            cooldown: BuffMarks::default(),
            lifeline: Lifeline::default(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_steraks_gage", &["steraks_gage"]),
            cooldown_buff: "steraks_gage_cooldown_buff",
            price: 1000,
            attack: 25,
            hp: 450,
            toughness: 20,
            effect_hp_percent_threshold: 30.0,
            effect_caster_hp_percent_shield: 45.0,
            effect_shield_seconds: 4.0,
            effect_cooldown_seconds: 90.0,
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
                attack,
                hp,
                toughness,
                effect_hp_percent_threshold,
                effect_caster_hp_percent_shield,
                effect_shield_seconds,
                effect_cooldown_seconds
            ]
        );
        self
    }
}

impl Default for SteraksGage {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for SteraksGage {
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
            attack: self.attack,
            hp: self.hp,
            toughness: self.toughness,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.lifeline.reset();
    }

    // Takes the bubble down when the shield is used up before its time.
    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        item_cooldowns::note(ctx, player, self.meta.key, || {
            item_cooldowns::buff_left(ctx, player, self.cooldown_buff)
        });
        self.lifeline.update(ctx, player);
    }

    // The host resolves the hit before this runs, so "damage that would take you
    // below the threshold" is read after the fact: the shield lands on the tick
    // the carrier crosses under it, and covers what comes next.
    fn on_damaged(
        &mut self,
        ctx: &mut StableSim<'_>,
        _player: usize,
        entity: usize,
        _attacker: usize,
        _damage: usize,
        _damage_type: DamageTypeV1,
        _attack_type: AttackTypeV1,
        _is_crit: bool,
    ) {
        let Some(entity_ref) = ctx.get_entity(entity) else {
            return;
        };
        // Not on the hit that kills: the shield and its cooldown would be spent
        // on a body.
        if !entity_ref.is_alive() || self.cooldown.holds(ctx, entity, self.cooldown_buff) {
            return;
        }

        let (current_hp, max_hp) = entity_ref.hp();
        if current_hp > percent_of(max_hp, self.effect_hp_percent_threshold) {
            return;
        }

        let shield = percent_of(max_hp, self.effect_caster_hp_percent_shield);
        if shield == 0 {
            return;
        }

        let duration = ticks(self.effect_shield_seconds);
        // The carrier's own shield takes its Heal and Shield Power: the API's
        // shields pass by the engine's add-shield, where it is applied.
        let shield = heal_shield_power::raised(shield, heal_shield_power::of(ctx, entity));
        ctx.entity_add_shield(entity, shield, duration);
        self.lifeline.raise(ctx, entity, duration);
        self.cooldown.add(
            ctx,
            entity,
            &BuffV1::timed(self.cooldown_buff, ticks(self.effect_cooldown_seconds)),
        );
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Hp,
            ItemTagV1::Ad,
            ItemTagV1::Toughness,
            ItemTagV1::Shield,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
