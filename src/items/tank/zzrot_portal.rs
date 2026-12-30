use mod_api_stable::*;

use crate::{
    is_enemy_champion, percent_of, ticks, ItemMeta, TICKS_PER_SECOND, VOIDSPAWN_UNIT,
};

const VOIDSPAWN_MOVE_SPEED: usize = 1600;
const GATE_DURATION_SECONDS: f64 = 120.0;
const GATE_COOLDOWN_SECONDS: f64 = 120.0;
const SUMMON_INTERVAL_SECONDS: f64 = 4.0;
// The portal's picture (`effects/zzrot_void_gate`), bound in
// `view/effects.view_effects`. One play is eight frames of 0.125 s; it is
// replayed on that beat for as long as the portal stands.
const GATE_EFFECT: &str = "riot_void_gate";
const GATE_PLAY_TICKS: usize = 60;
const POINT_RUNNER_BUILD_TICKS: usize = (2.0 * TICKS_PER_SECOND) as usize;
const POINT_RUNNER_RANGE: u64 = 100_000;

#[derive(Clone, Debug)]
pub struct ZzrotPortal {
    meta: ItemMeta,
    price: usize,
    defence: i32,
    magic_resistance: i32,
    gate_cooldown: usize,
    gate_remaining: usize,
    summon_remaining: usize,
    summon_count: usize,
    gate_pos: Option<(u64, u64)>,
    // Ticks until the picture is played again.
    gate_until_play: usize,
    point_runner_ticks: usize,
    point_runner_buff_cooldown: usize,
}

impl ZzrotPortal {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "zzrot_portal",
                &["aegis_of_the_legion"],
                &["radiant_zzrot_portal"],
            ),
            price: 2800,
            defence: 55,
            magic_resistance: 55,
            gate_cooldown: 0,
            gate_remaining: 0,
            summon_remaining: 0,
            summon_count: 0,
            gate_pos: None,
            gate_until_play: 0,
            point_runner_ticks: 0,
            point_runner_buff_cooldown: 0,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_zzrot_portal", &["zzrot_portal"]),
            price: 3500,
            defence: 55,
            magic_resistance: 55,
            ..Self::base()
        }
    }

    pub fn with_config(_cfg: &crate::config::ItemConfig) -> Self {
        Self::base()
    }

    pub fn radiant_with_config(_cfg: &crate::config::ItemConfig) -> Self {
        Self::radiant()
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
        self.summon_count = 0;
        self.gate_pos = None;
        self.gate_until_play = 0;
        self.point_runner_ticks = 0;
        self.point_runner_buff_cooldown = 0;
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
            let Some(pos) = ctx.get_entity(caster).map(|c| c.pos()) else {
                return;
            };
            self.gate_pos = Some(pos);
            self.gate_until_play = 0;
            self.gate_remaining = ticks(GATE_DURATION_SECONDS);
            self.summon_remaining = ticks(SUMMON_INTERVAL_SECONDS);
            self.summon_count = 0;
            self.gate_cooldown = ticks(GATE_COOLDOWN_SECONDS);
        }
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        self.gate_cooldown = self.gate_cooldown.saturating_sub(1);

        if self.gate_remaining > 0 {
            self.draw_gate(ctx, player);
            self.gate_remaining -= 1;
            self.summon_remaining = self.summon_remaining.saturating_sub(1);
            if self.summon_remaining == 0 {
                self.summon_remaining = ticks(SUMMON_INTERVAL_SECONDS);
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
    // Keeps the portal's picture up. It stands through its carrier's death, as
    // the portal does, so a dead carrier is not ruled out here.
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

        self.summon_count += 1;
        let attack = if self.summon_count == 1 || self.summon_count % 4 == 0 {
            percent_of(max_hp, 15.0)
        } else {
            0
        };
        let stat = StatV1 {
            hp: percent_of(max_hp, 30.0),
            defence: percent_of(carrier_stat.defence as usize, 30.0),
            magic_resistance: percent_of(carrier_stat.magic_resistance as usize, 30.0),
            move_speed: VOIDSPAWN_MOVE_SPEED,
            ..Default::default()
        };
        ctx.spawn_unit(
            VOIDSPAWN_UNIT,
            carrier,
            team,
            x,
            y,
            ticks(120.0) as u64,
            &stat,
            &UnitAttackV1 {
                attack,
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
            return;
        };

        let near_structure = (0..ctx.entity_count()).any(|index| {
            ctx.entity_at(index).is_some_and(|entity| {
                if !entity.is_tower() {
                    return false;
                }
                let (x, y) = entity.pos();
                let dx = pos.0.abs_diff(x);
                let dy = pos.1.abs_diff(y);
                dx * dx + dy * dy <= POINT_RUNNER_RANGE * POINT_RUNNER_RANGE
            })
        });
        let near_gate = self
            .gate_pos
            .is_some_and(|gate| pos.0.abs_diff(gate.0) * pos.0.abs_diff(gate.0)
                + pos.1.abs_diff(gate.1) * pos.1.abs_diff(gate.1)
                <= POINT_RUNNER_RANGE * POINT_RUNNER_RANGE);

        if near_structure || near_gate {
            self.point_runner_ticks =
                (self.point_runner_ticks + 1).min(POINT_RUNNER_BUILD_TICKS);
        } else {
            self.point_runner_ticks = 0;
        }

        self.point_runner_buff_cooldown =
            self.point_runner_buff_cooldown.saturating_sub(1);
        if self.point_runner_ticks > 0 && self.point_runner_buff_cooldown == 0 {
            let bonus = (20 * self.point_runner_ticks / POINT_RUNNER_BUILD_TICKS) as i32;
            let mut buff = BuffV1::timed("zzrot_point_runner", 60);
            buff.move_speed_mult = bonus;
            ctx.add_buff(
                entity,
                &buff,
            );
            self.point_runner_buff_cooldown = 58;
        }
    }
}
