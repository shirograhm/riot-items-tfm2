use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{
    apply_config, is_enemy_champion, item_cooldowns, percent_of, refresh_buff, ticks, voidspawns,
    ItemMeta, BUFF_REFRESH_DURATION_TICKS, BUFF_REFRESH_PERIOD_TICKS, DISTANCE_UNITS_PER_RANGE,
    VOIDSPAWN_UNIT,
};

const VOIDSPAWN_MOVE_SPEED: usize = 1600;
// The least time between two Voidspawns, whatever the config says: at none, a
// gate would fill the map in seconds.
const MIN_SUMMON_INTERVAL_SECONDS: f64 = 1.0;
// The portal's picture (`effects/zzrot_void_gate`), bound in
// `view/effects.view_effects`. One play is eight frames of 0.125 s; it is
// replayed on that beat for as long as the portal stands.
const GATE_EFFECT: &str = "riot_void_gate";
const GATE_PLAY_TICKS: usize = 60;
const POINT_RUNNER_BUFF: &str = "zzrot_point_runner";
// The steps the bonus move speed is built up in.
const POINT_RUNNER_STEPS: usize = 5;
const STRUCTURE_CHECK_TICKS: usize = 6;

#[derive(Clone, Debug)]
pub struct ZzrotPortal {
    meta: ItemMeta,
    price: usize,
    defence: i32,
    magic_resistance: i32,
    // Void Gate: how long it stands, and how long after it opened another may.
    effect_duration_seconds: f64,
    effect_cooldown_seconds: f64,
    effect_summon_interval_seconds: f64,
    // How long a Voidspawn lives at full strength and how long it then takes to
    // waste away (`utils/voidspawns.rs`, which also sends it at a structure),
    // its share (%) of the carrier's health and resistances, and the share of
    // their maximum health its attacks deal.
    effect_summon_duration_seconds: f64,
    effect_summon_decay_seconds: f64,
    effect_summon_stat_percent: f64,
    effect_caster_hp_percent_damage: f64,
    // Point Runner: the bonus once built up, how long that takes, and from how
    // far a turret or the gate counts.
    effect_move_speed_mult: i32,
    effect_charge_seconds: f64,
    effect_max_distance: usize,
    // Non-vital stats (internals)
    gate_cooldown: usize,
    gate_remaining: usize,
    summon_remaining: usize,
    // The Voidspawn summoned last tick. It is marked a tick later, once it is
    // in the match.
    unmarked: Option<usize>,
    gate_pos: Option<(u64, u64)>,
    // Ticks until the picture is played again.
    gate_until_play: usize,
    point_runner_ticks: usize,
    // The bonus last put up, and the ticks until it is put up again.
    point_runner_bonus: i32,
    point_runner_buff_cooldown: usize,
    // Whether a tower was in range at the last look, and the ticks until the
    // next.
    near_structure: bool,
    structure_check: usize,
}

impl ZzrotPortal {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "zzrot_portal",
                &["aegis_of_the_legion"],
                &["radiant_zzrot_portal"],
            ),
            price: 700,
            defence: 55,
            magic_resistance: 55,
            effect_duration_seconds: 120.0,
            effect_cooldown_seconds: 120.0,
            effect_summon_interval_seconds: 10.0,
            effect_summon_duration_seconds: 15.0,
            effect_summon_decay_seconds: 5.0,
            effect_summon_stat_percent: 30.0,
            effect_caster_hp_percent_damage: 2.0,
            effect_move_speed_mult: 20,
            effect_charge_seconds: 2.0,
            effect_max_distance: 100,
            // Non-vital stats (internals)
            gate_cooldown: 0,
            gate_remaining: 0,
            summon_remaining: 0,
            unmarked: None,
            gate_pos: None,
            gate_until_play: 0,
            point_runner_ticks: 0,
            point_runner_bonus: 0,
            point_runner_buff_cooldown: 0,
            near_structure: false,
            structure_check: 0,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_zzrot_portal", &["zzrot_portal"]),
            price: 1000,
            defence: 75,
            magic_resistance: 75,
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
                defence,
                magic_resistance,
                effect_duration_seconds,
                effect_cooldown_seconds,
                effect_summon_interval_seconds,
                effect_summon_duration_seconds,
                effect_summon_decay_seconds,
                effect_summon_stat_percent,
                effect_caster_hp_percent_damage,
                effect_move_speed_mult,
                effect_charge_seconds,
                effect_max_distance
            ]
        );
        self
    }

    fn summon_interval(&self) -> usize {
        ticks(
            self.effect_summon_interval_seconds
                .max(MIN_SUMMON_INTERVAL_SECONDS),
        )
    }

    fn in_point_runner_range(&self, from: (u64, u64), to: (u64, u64)) -> bool {
        let range = (self.effect_max_distance * DISTANCE_UNITS_PER_RANGE) as u64;
        let dx = from.0.abs_diff(to.0);
        let dy = from.1.abs_diff(to.1);
        dx * dx + dy * dy <= range * range
    }
}

impl Default for ZzrotPortal {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for ZzrotPortal {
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
            defence: self.defence,
            magic_resistance: self.magic_resistance,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.gate_cooldown = 0;
        self.gate_remaining = 0;
        self.summon_remaining = 0;
        self.unmarked = None;
        self.gate_pos = None;
        self.gate_until_play = 0;
        self.point_runner_ticks = 0;
        self.point_runner_bonus = 0;
        self.point_runner_buff_cooldown = 0;
        self.near_structure = false;
        self.structure_check = 0;
    }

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
        if self.gate_cooldown > 0 || self.gate_remaining > 0 {
            return;
        }
        if !matches!(attack_type, AttackTypeV1::BaseAttack | AttackTypeV1::Skill) {
            return;
        }
        if is_enemy_champion(ctx, caster, target) {
            let duration = ticks(self.effect_duration_seconds);
            if duration == 0 {
                return;
            }
            let Some(pos) = ctx.get_entity(caster).map(|c| c.pos()) else {
                return;
            };
            self.gate_pos = Some(pos);
            self.gate_until_play = 0;
            self.gate_remaining = duration;
            self.summon_remaining = self.summon_interval();
            self.gate_cooldown = ticks(self.effect_cooldown_seconds);
        }
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.gate_cooldown = self.gate_cooldown.saturating_sub(1);
        item_cooldowns::note(ctx, player, self.meta.key, || self.gate_cooldown);

        if let Some(voidspawn) = self.unmarked.take() {
            voidspawns::mark(
                ctx,
                voidspawn,
                ticks(self.effect_summon_duration_seconds),
                ticks(self.effect_summon_decay_seconds),
            );
        }

        if self.gate_remaining > 0 {
            self.draw_gate(ctx, player);
            self.gate_remaining -= 1;
            self.summon_remaining = self.summon_remaining.saturating_sub(1);
            if self.summon_remaining == 0 {
                self.summon_remaining = self.summon_interval();
                self.summon_voidspawn(ctx, player);
            }
            if self.gate_remaining == 0 {
                self.gate_pos = None;
            }
        }

        self.update_point_runner(ctx, player);
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::HpRegen,
            ItemTagV1::Defense,
            ItemTagV1::MagicResistance,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Defense
    }
}

impl ZzrotPortal {
    // Keeps the portal's picture up. The engine runs no `update` while the
    // carrier is dead and `on_spawn` closes the gate, so both end with them.
    fn draw_gate(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        if self.gate_until_play == 0 {
            let Some((x, y)) = self.gate_pos else {
                return;
            };
            let Some(carrier) = ctx
                .get_player(player)
                .and_then(|p| p.champion())
                .map(|c| c.id())
            else {
                return;
            };
            ctx.play_view_effect(GATE_EFFECT, carrier, &InputTargetV1::pos(x, y), 0, 0, 0);
            self.gate_until_play = GATE_PLAY_TICKS;
        }
        self.gate_until_play -= 1;
    }

    fn summon_voidspawn(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        let Some((carrier, team, max_hp, carrier_stat)) = ctx
            .get_player(player)
            .and_then(|p| p.champion())
            .filter(|c| c.is_alive())
            .map(|c| (c.id(), c.team(), c.hp().1, c.stat()))
        else {
            return;
        };
        let Some((x, y)) = self.gate_pos else {
            return;
        };

        let stat = StatV1 {
            hp: percent_of(max_hp, self.effect_summon_stat_percent).max(1),
            defence: percent_of(
                carrier_stat.defence as usize,
                self.effect_summon_stat_percent,
            ),
            magic_resistance: percent_of(
                carrier_stat.magic_resistance as usize,
                self.effect_summon_stat_percent,
            ),
            move_speed: VOIDSPAWN_MOVE_SPEED,
            ..Default::default()
        };
        let life =
            ticks(self.effect_summon_duration_seconds) + ticks(self.effect_summon_decay_seconds);
        self.unmarked = ctx.spawn_unit(
            VOIDSPAWN_UNIT,
            carrier,
            team,
            x,
            y,
            life.max(1) as u64,
            &stat,
            &UnitAttackV1 {
                attack: percent_of(max_hp, self.effect_caster_hp_percent_damage),
                ..Default::default()
            },
        );
    }

    fn update_point_runner(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        let Some((entity, pos)) = ctx
            .get_player(player)
            .and_then(|p| p.champion())
            .filter(|c| c.is_alive())
            .map(|c| (c.id(), c.pos()))
        else {
            self.point_runner_ticks = 0;
            self.point_runner_bonus = 0;
            return;
        };

        // Towers never move and the carrier crosses the range slowly, so the walk
        // over every unit is not made each tick.
        if self.structure_check == 0 {
            self.structure_check = STRUCTURE_CHECK_TICKS;
            self.near_structure = (0..ctx.entity_count())
                .filter_map(|index| ctx.entity_at(index))
                .any(|entity| {
                    entity.is_tower()
                        && entity.is_alive()
                        && self.in_point_runner_range(pos, entity.pos())
                });
        }
        self.structure_check -= 1;

        let near_gate = self
            .gate_pos
            .is_some_and(|gate| self.in_point_runner_range(pos, gate));
        self.point_runner_buff_cooldown = self.point_runner_buff_cooldown.saturating_sub(1);
        if !self.near_structure && !near_gate {
            self.point_runner_ticks = 0;
            self.point_runner_bonus = 0;
            return;
        }
        let build_ticks = ticks(self.effect_charge_seconds).max(1);
        self.point_runner_ticks = (self.point_runner_ticks + 1).min(build_ticks);

        // The bonus climbs in steps, each put up as it is reached; at the top it
        // is only kept from running out.
        let step = POINT_RUNNER_STEPS * self.point_runner_ticks / build_ticks;
        let bonus = self.effect_move_speed_mult * step as i32 / POINT_RUNNER_STEPS as i32;
        if bonus == 0 || (bonus == self.point_runner_bonus && self.point_runner_buff_cooldown > 0) {
            return;
        }
        let mut buff = BuffV1::timed(POINT_RUNNER_BUFF, BUFF_REFRESH_DURATION_TICKS);
        buff.move_speed_mult = bonus;
        refresh_buff(ctx, entity, POINT_RUNNER_BUFF, &buff);
        self.point_runner_bonus = bonus;
        self.point_runner_buff_cooldown = BUFF_REFRESH_PERIOD_TICKS;
    }
}
