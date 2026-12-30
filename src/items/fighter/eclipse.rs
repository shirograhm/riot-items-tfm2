use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{apply_config, has_buff, heal_shield_power, percent_of, ticks, BuffMarks, ItemMeta};

#[derive(Clone, Debug)]
pub struct Eclipse {
    meta: ItemMeta,
    mark_buff: &'static str,
    cooldown_buff: &'static str,
    price: usize,
    attack: i32,
    skill_cooldown_mult: i32,
    effect_hp_percent_damage: f64,
    effect_bonus_flat_shield: usize,
    effect_ad_percent_shield: f64,
    effect_duration_seconds: f64,
    effect_shield_seconds: f64,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    cooldown: BuffMarks,
}

impl Eclipse {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base("eclipse", &["caulfields_warhammer"], &["radiant_eclipse"]),
            mark_buff: "eclipse_mark",
            cooldown_buff: "eclipse_cooldown",
            price: 650,
            attack: 40,
            skill_cooldown_mult: 15,
            effect_hp_percent_damage: 5.0,
            effect_bonus_flat_shield: 100,
            effect_ad_percent_shield: 15.0,
            effect_duration_seconds: 2.0,
            effect_shield_seconds: 2.0,
            effect_cooldown_seconds: 6.0,
            // Non-vital stats (internals)
            cooldown: BuffMarks::default(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_eclipse", &["eclipse"]),
            mark_buff: "radiant_eclipse_mark",
            cooldown_buff: "radiant_eclipse_cooldown",
            price: 1000,
            attack: 65,
            skill_cooldown_mult: 15,
            effect_hp_percent_damage: 8.0,
            effect_bonus_flat_shield: 120,
            effect_ad_percent_shield: 20.0,
            effect_duration_seconds: 2.0,
            effect_shield_seconds: 2.0,
            effect_cooldown_seconds: 6.0,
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
                skill_cooldown_mult,
                effect_hp_percent_damage,
                effect_bonus_flat_shield,
                effect_ad_percent_shield,
                effect_duration_seconds,
                effect_shield_seconds,
                effect_cooldown_seconds
            ]
        );
        self
    }
}

impl Default for Eclipse {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for Eclipse {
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
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    // `on_attack` rather than `on_skill_hit` because it is the one hook that
    // sees auto-attacks *and* ability hits, which is exactly the trigger set.
    fn on_attack(
        &mut self,
        ctx: &mut StableSim<'_>,
        caster: usize,
        target: usize,
        _damage: &mut usize,
        _damage_type: DamageTypeV1,
        attack_type: AttackTypeV1,
        _is_crit: bool,
    ) {
        // Only the two trigger types the passive names. Leaving `Item` out is
        // what keeps the proc's own damage below from re-entering this hook,
        // and `Dot`/`Well` ticks from feeding the mark.
        if !matches!(attack_type, AttackTypeV1::BaseAttack | AttackTypeV1::Skill) {
            return;
        }

        // Everything read off an entity happens here, before the first `&mut
        // ctx` call: `StableEntity` borrows the sim immutably and the mutations
        // below need it back.
        let (marked, on_cooldown, target_max_hp, caster_attack) = {
            let Some(target_ref) = ctx.get_entity(target) else {
                return;
            };
            if !target_ref.is_champion() {
                return;
            }
            let Some(caster_ref) = ctx.get_entity(caster) else {
                return;
            };
            (
                has_buff(&target_ref, self.mark_buff),
                self.cooldown.holds(ctx, target, self.cooldown_buff),
                target_ref.hp().1,
                caster_ref.stat().attack,
            )
        };

        if !marked {
            // A hit that lands while this target is still cooling down re-marks
            // as normal, so the mark is already up when the cooldown ends.
            ctx.add_buff(
                target,
                &BuffV1::timed(self.mark_buff, ticks(self.effect_duration_seconds)),
            );
            return;
        }

        if on_cooldown {
            return;
        }

        // Consume: one `entity_remove_buff` clears every instance, including
        // duplicate marks a multi-hit cast stacks up before a fresh buff is
        // visible (~3 ticks).
        ctx.entity_remove_buff(target, self.mark_buff);

        let bonus_damage = percent_of(target_max_hp, self.effect_hp_percent_damage);
        ctx.deal_damage(caster, target, bonus_damage, 0, AttackTypeV1::Item);

        let shield = self.effect_bonus_flat_shield
            + percent_of(caster_attack, self.effect_ad_percent_shield);
        // The carrier's own shield takes its Heal and Shield Power: the API's
        // shields pass by the engine's add-shield, where it is applied.
        let shield = heal_shield_power::raised(shield, heal_shield_power::of(ctx, caster));
        ctx.entity_add_shield(caster, shield, ticks(self.effect_shield_seconds));

        // The cooldown rides the target, not the carrier: Ever Rising Moon is
        // spent per champion hit, so a second enemy can be procced immediately.
        self.cooldown.add(
            ctx,
            target,
            &BuffV1::timed(self.cooldown_buff, ticks(self.effect_cooldown_seconds)),
        );
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Ad,
            ItemTagV1::CooltimeReduce,
            ItemTagV1::HpPercentDamage,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
