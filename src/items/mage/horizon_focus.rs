use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{apply_config, is_enemy_champion, ticks, ItemMeta, DISTANCE_UNITS_PER_RANGE};

// Hypershot: ability damage to an enemy champion from far enough away marks
// them, and the carrier deals more damage to whoever it has marked, the hit that
// marks included.
//
// Only the carrier's own damage grows, so the marks are kept here and not as a
// buff on the enemy, which every attacker would gain from.
#[derive(Clone, Debug)]
pub struct HorizonFocus {
    meta: ItemMeta,
    price: usize,
    magic_power: i32,
    skill_cooldown_mult: i32,
    effect_percent_bonus_damage: f64,
    effect_max_distance: usize,
    effect_duration_seconds: f64,
    // Non-vital stats (internals)
    marks: Vec<(usize, usize)>,
}

impl HorizonFocus {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "horizon_focus",
                &["staff_of_rapture"],
                &["radiant_horizon_focus"],
            ),
            price: 750,
            magic_power: 55,
            skill_cooldown_mult: 15,
            effect_percent_bonus_damage: 10.0,
            effect_max_distance: 60,
            effect_duration_seconds: 6.0,
            // Non-vital stats (internals)
            marks: Vec::new(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_horizon_focus", &["horizon_focus"]),
            price: 1050,
            magic_power: 95,
            skill_cooldown_mult: 20,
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
                magic_power,
                skill_cooldown_mult,
                effect_percent_bonus_damage,
                effect_max_distance,
                effect_duration_seconds
            ]
        );
        self
    }

    // Marks `target` until `until`, in place of a mark it already has.
    fn mark(&mut self, target: usize, now: usize, until: usize) {
        self.marks
            .retain(|&(marked, ends)| marked != target && ends > now);
        self.marks.push((target, until));
    }

    fn marked(&self, target: usize, now: usize) -> bool {
        self.marks
            .iter()
            .any(|&(marked, ends)| marked == target && ends > now)
    }
}

impl Default for HorizonFocus {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for HorizonFocus {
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
            magic_power: self.magic_power,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.marks.clear();
    }

    fn on_attack(
        &mut self,
        ctx: &mut StableSim<'_>,
        caster: usize,
        target: usize,
        damage: &mut usize,
        _damage_type: DamageTypeV1,
        attack_type: AttackTypeV1,
        _is_crit: bool,
    ) {
        if !is_enemy_champion(ctx, caster, target) {
            return;
        }
        let now = ctx.tick();
        // A burn left by an ability does not mark: by then the carrier may have
        // walked away from where they cast it.
        if attack_type == AttackTypeV1::Skill {
            let range = (self.effect_max_distance * DISTANCE_UNITS_PER_RANGE) as u64;
            if ctx.distance_sq(caster, target) >= range * range {
                self.mark(target, now, now + ticks(self.effect_duration_seconds));
            }
        }
        if self.marked(target, now) {
            let scaling = 1.0 + self.effect_percent_bonus_damage / 100.0;
            *damage = (*damage as f64 * scaling).round() as usize;
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Ap, ItemTagV1::CooltimeReduce]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Magic
    }
}
