use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{
    apply_config, heal_shield_power, item_cooldowns, percent_of, percent_of_i32, sized_range, ticks,
    ItemMeta, AURA_DURATION_TICKS, AURA_REFRESH_TICKS,
};

#[derive(Clone, Debug)]
pub struct LocketOfTheIronSolari {
    meta: ItemMeta,
    aura_buff: &'static str,
    price: usize,
    hp: i32,
    defence: i32,
    magic_resistance: i32,
    skill_cooldown_mult: i32,
    effect_bonus_defence: i32,
    effect_bonus_magic_resistance: i32,
    effect_bonus_hp_regen: i32,
    effect_minion_percent: f64,
    effect_max_distance: usize,
    effect_hp_percent_threshold: f64,
    effect_min_shield: usize,
    effect_max_shield: usize,
    effect_shield_seconds: f64,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    refresh_cooldown: usize,
    devotion_cooldown: usize,
}

impl LocketOfTheIronSolari {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "locket_of_the_iron_solari",
                &["aegis_of_the_legion"],
                &["radiant_locket_of_the_iron_solari"],
            ),
            aura_buff: "locket_of_the_iron_solari_aura",
            price: 550,
            hp: 150,
            defence: 20,
            magic_resistance: 30,
            skill_cooldown_mult: 10,
            effect_bonus_defence: 6,
            effect_bonus_magic_resistance: 12,
            effect_bonus_hp_regen: 3,
            effect_minion_percent: 150.0,
            effect_max_distance: 100,
            effect_hp_percent_threshold: 50.0,
            effect_min_shield: 170,
            effect_max_shield: 225,
            effect_shield_seconds: 2.5,
            effect_cooldown_seconds: 90.0,
            // Non-vital stats (internals)
            refresh_cooldown: 0,
            devotion_cooldown: 0,
        }
    }

    // Radiant buys a bigger stat line, a second aura instance and a bigger
    // Devotion shield — but not a stronger Legion: the resistances it hands out
    // are the base item's.
    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant(
                "radiant_locket_of_the_iron_solari",
                &["locket_of_the_iron_solari"],
            ),
            aura_buff: "radiant_locket_of_the_iron_solari_aura",
            price: 850,
            hp: 250,
            defence: 40,
            magic_resistance: 50,
            skill_cooldown_mult: 15,
            effect_min_shield: 295,
            effect_max_shield: 350,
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
                defence,
                magic_resistance,
                skill_cooldown_mult,
                effect_bonus_defence,
                effect_bonus_magic_resistance,
                effect_bonus_hp_regen,
                effect_minion_percent,
                effect_max_distance,
                effect_hp_percent_threshold,
                effect_min_shield,
                effect_max_shield,
                effect_shield_seconds,
                effect_cooldown_seconds
            ]
        );
        self
    }

    // Level 1 pays `effect_min_shield` and level 12 pays `effect_max_shield`,
    // the same eleven-step ramp `rite_of_ruin` uses for Salvage the Wreckage.
    fn shield_amount(&self, level: usize) -> usize {
        let per_level =
            (self.effect_max_shield.saturating_sub(self.effect_min_shield) as f64 / 11.0).round()
                as usize;
        self.effect_min_shield + level.saturating_sub(1) * per_level
    }

    // Devotion. The hit is resolved before `on_damaged`, so the shield lands on
    // the tick the carrier crosses under the threshold, as `steraks_gage` reads
    // Lifeline. The cooldown is an item-side counter, since `has_buff` is blind
    // for a few ticks and a fast second hit would get the shield twice.
    fn cast_devotion(&mut self, ctx: &mut StableSim<'_>, caster: usize) {
        if self.devotion_cooldown > 0 {
            return;
        }
        let Some(caster_ref) = ctx.get_entity(caster) else {
            return;
        };
        let (current_hp, max_hp) = caster_ref.hp();
        if current_hp > percent_of(max_hp, self.effect_hp_percent_threshold) {
            return;
        }
        let caster_team = caster_ref.team();
        let shield = self.shield_amount(caster_ref.level());
        if shield == 0 {
            return;
        }

        let range = sized_range(ctx, caster, self.effect_max_distance);
        let range_sq = range * range;

        // Champions only — Legion is the half of the item that looks after
        // minions, and Devotion says "allied champions".
        let mut targets = vec![caster];
        for index in 0..ctx.champion_count() {
            let id = ctx.champion_id_at(index);
            if id == caster {
                continue;
            }
            let Some(ally_ref) = ctx.get_entity(id) else {
                continue;
            };
            if !ally_ref.is_alive() || ally_ref.team() != caster_team {
                continue;
            }
            if ctx.distance_sq(caster, id) > range_sq {
                continue;
            }
            targets.push(id);
        }

        let duration = ticks(self.effect_shield_seconds);
        // Every shield, the carrier's own included, takes the carrier's heal
        // and shield power: the API's shields pass by the engine's add-shield,
        // where it is applied.
        let amount = heal_shield_power::raised(shield, heal_shield_power::of(ctx, caster));
        for id in targets {
            ctx.entity_add_shield(id, amount, duration);
        }
        self.devotion_cooldown = ticks(self.effect_cooldown_seconds);
    }

    fn apply_aura(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        if self.refresh_cooldown > 0 {
            self.refresh_cooldown -= 1;
            return;
        }

        let Some(player_ref) = ctx.get_player(player) else {
            return;
        };
        let Some(caster) = player_ref.champion() else {
            return;
        };
        let caster_id = caster.id();
        let caster_team = caster.team();

        let range = sized_range(ctx, caster_id, self.effect_max_distance);
        let range_sq = range * range;

        let mut targets: Vec<(usize, bool)> = Vec::new();
        for index in 0..ctx.entity_count() {
            let Some(entity_ref) = ctx.entity_at(index) else {
                continue;
            };
            let id = entity_ref.id();
            if !entity_ref.is_alive() || entity_ref.team() != caster_team || id == caster_id {
                continue;
            }
            let is_minion = entity_ref.is_minion();
            // Towers are allied entities too, and Legion is not meant for them.
            if !is_minion && !entity_ref.is_champion() {
                continue;
            }
            if ctx.distance_sq(caster_id, id) > range_sq {
                continue;
            }
            targets.push((id, is_minion));
        }

        for (id, is_minion) in targets {
            let scale = |value: i32| {
                if is_minion {
                    percent_of_i32(value, self.effect_minion_percent)
                } else {
                    value
                }
            };
            // Replace rather than skip-if-present, both within this tick, so the
            // ally never spends a stretch of the cycle without the bonus.
            ctx.entity_remove_buff(id, self.aura_buff);
            ctx.add_buff(
                id,
                &BuffV1 {
                    defence: scale(self.effect_bonus_defence),
                    magic_resistance: scale(self.effect_bonus_magic_resistance),
                    hp_regen: scale(self.effect_bonus_hp_regen),
                    ..BuffV1::timed(self.aura_buff, AURA_DURATION_TICKS)
                },
            );
        }

        self.refresh_cooldown = AURA_REFRESH_TICKS;
    }
}

impl Default for LocketOfTheIronSolari {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for LocketOfTheIronSolari {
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
            defence: self.defence,
            magic_resistance: self.magic_resistance,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        self.refresh_cooldown = 0;
        self.devotion_cooldown = 0;
        self.apply_aura(ctx, player);
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.devotion_cooldown = self.devotion_cooldown.saturating_sub(1);
        item_cooldowns::note(ctx, player, self.meta.key, || self.devotion_cooldown);
        self.apply_aura(ctx, player);
    }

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
        self.cast_devotion(ctx, entity);
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Hp,
            ItemTagV1::Defense,
            ItemTagV1::MagicResistance,
            ItemTagV1::CooltimeReduce,
            ItemTagV1::Shield,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Support
    }
}
