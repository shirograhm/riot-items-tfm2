use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{
    apply_config, heal_shield_power, item_cooldowns, percent_of, refresh_buff, ticks, ItemMeta,
    Lifeline,
};

// One name for both tiers: a champion holds one Maw at a time.
const OMNIVAMP_BUFF: &str = "maw_of_malmortius_omnivamp";

// Lifeline: Taking magic damage that leaves you below 30% health grants a
// shield for 3 seconds that absorbs 200 + 100% of your Attack Damage, and 10%
// Omnivamp for 8 seconds (75 second cooldown).
//
// League's shield only absorbs magic damage. The API has one kind of shield, so
// here only the trigger asks for magic damage and the shield takes any. The
// omnivamp, which League keeps until the end of combat, runs for a set time.
//
// While the shield is up the carrier shows Lifeline's bubble
// ([`crate::Lifeline`]), shared with Sterak's Gage and Immortal Shieldbow.
#[derive(Clone, Debug)]
pub struct MawOfMalmortius {
    meta: ItemMeta,
    price: usize,
    attack: i32,
    magic_resistance: i32,
    skill_cooldown_mult: i32,
    effect_hp_percent_threshold: f64,
    effect_bonus_flat_shield: usize,
    effect_ad_percent_shield: f64,
    effect_shield_seconds: f64,
    effect_vamp: i32,
    effect_duration_seconds: f64,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    lifeline_cooldown: usize,
    lifeline: Lifeline,
}

impl MawOfMalmortius {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "maw_of_malmortius",
                &["caulfields_warhammer"],
                &["radiant_maw_of_malmortius"],
            ),
            price: 750,
            attack: 30,
            magic_resistance: 30,
            skill_cooldown_mult: 10,
            effect_hp_percent_threshold: 30.0,
            effect_bonus_flat_shield: 200,
            effect_ad_percent_shield: 100.0,
            effect_shield_seconds: 3.0,
            effect_vamp: 10,
            effect_duration_seconds: 8.0,
            effect_cooldown_seconds: 75.0,
            // Non-vital stats (internals)
            lifeline_cooldown: 0,
            lifeline: Lifeline::default(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_maw_of_malmortius", &["maw_of_malmortius"]),
            price: 1050,
            attack: 45,
            magic_resistance: 45,
            skill_cooldown_mult: 15,
            // Lifeline itself is unchanged: Radiant buys the stat line only.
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
                magic_resistance,
                skill_cooldown_mult,
                effect_hp_percent_threshold,
                effect_bonus_flat_shield,
                effect_ad_percent_shield,
                effect_shield_seconds,
                effect_vamp,
                effect_duration_seconds,
                effect_cooldown_seconds
            ]
        );
        self
    }
}

impl Default for MawOfMalmortius {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for MawOfMalmortius {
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
            magic_resistance: self.magic_resistance,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.lifeline.reset();
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.lifeline_cooldown = self.lifeline_cooldown.saturating_sub(1);
        item_cooldowns::note(ctx, player, self.meta.key, || self.lifeline_cooldown);
        // Takes the bubble down when the shield is used up before its time.
        self.lifeline.update(ctx, player);
    }

    // The hit is resolved before this runs, so the threshold is read after it:
    // the shield lands on the first magic hit that leaves the carrier under it,
    // and covers what comes next. A lethal hit is ignored rather than burn the
    // cooldown on a corpse.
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
        if damage == 0 || damage_type != DamageTypeV1::Ap || self.lifeline_cooldown > 0 {
            return;
        }
        let Some(entity_ref) = ctx.get_entity(entity) else {
            return;
        };
        if !entity_ref.is_alive() {
            return;
        }
        let (current_hp, max_hp) = entity_ref.hp();
        if current_hp > percent_of(max_hp, self.effect_hp_percent_threshold) {
            return;
        }

        let shield = self.effect_bonus_flat_shield
            + percent_of(entity_ref.stat().attack, self.effect_ad_percent_shield);
        if shield > 0 {
            let duration = ticks(self.effect_shield_seconds);
            // The carrier's own shield takes its Heal and Shield Power: the API's
            // shields pass by the engine's add-shield, where it is applied.
            let shield = heal_shield_power::raised(shield, heal_shield_power::of(ctx, entity));
            ctx.entity_add_shield(entity, shield, duration);
            self.lifeline.raise(ctx, entity, duration);
        }
        if self.effect_vamp > 0 {
            refresh_buff(
                ctx,
                entity,
                OMNIVAMP_BUFF,
                &BuffV1 {
                    vamp: self.effect_vamp,
                    ..BuffV1::timed(OMNIVAMP_BUFF, ticks(self.effect_duration_seconds))
                },
            );
        }
        self.lifeline_cooldown = ticks(self.effect_cooldown_seconds);
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Ad,
            ItemTagV1::MagicResistance,
            ItemTagV1::CooltimeReduce,
            ItemTagV1::Shield,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
