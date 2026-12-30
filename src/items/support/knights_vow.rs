use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{
    apply_config, has_buff, heal_shield_power, percent_of, sized_range, ItemMeta,
    BUFF_REFRESH_DURATION_TICKS, BUFF_REFRESH_PERIOD_TICKS,
};

// On the Worthy ally, one name for both tiers. Also how a second carrier sees
// that an ally is taken.
const WORTHY_BUFF: &str = "knights_vow_worthy";
// How often the Worthy ally is chosen again.
const CHOOSE_TICKS: usize = 30;
// How often the ally's damage statistic is read: each read serialises it.
const DEALT_TICKS: usize = 15;

// The ally the carrier is tethered to, and what was last read of them.
#[derive(Clone, Debug)]
struct Worthy {
    player: usize,
    entity: usize,
    hp: usize,
    // Ticks until the damage reduction is put up again; `None` while it is down.
    shared: Option<usize>,
    // The damage they have dealt this match, `None` when it cannot be read.
    dealt: Option<u64>,
    dealt_in: usize,
    // Living enemy champions' health, and what they lost since `dealt`.
    enemies: Vec<(usize, usize)>,
    enemies_lost: usize,
}

fn damage_dealt(ctx: &StableSim<'_>, player: usize) -> Option<u64> {
    let json = ctx.get_player(player)?.statistics_json("deal")?;
    let dealt: f64 = serde_json::from_str(&json).ok()?;
    (dealt >= 0.0).then_some(dealt as u64)
}

fn enemy_health(ctx: &StableSim<'_>, team: usize) -> Vec<(usize, usize)> {
    (0..ctx.champion_count())
        .filter_map(|index| ctx.get_entity(ctx.champion_id_at(index)))
        .filter(|entity_ref| entity_ref.team() != team)
        .map(|entity_ref| (entity_ref.id(), entity_ref.hp().0))
        .collect()
}

// Pledge: the allied champion near the carrier with the most Attack Damage or
// Ability Power is Worthy. Chosen by the item, as nobody is there to click one.
//
// Sacrifice: while the carrier is above 30% health, the Worthy ally takes 14%
// less damage and the carrier loses that share as health instead. The carrier
// also heals for 12% of the damage the Worthy ally deals to champions.
//
// The host only tells an item of its own carrier's hits, so both halves are read
// off the match. What the ally took is the health they lost. What they dealt is
// their damage statistic, held to the health enemy champions lost meanwhile, so
// that hitting minions or a tower heals nothing.
#[derive(Clone, Debug)]
pub struct KnightsVow {
    meta: ItemMeta,
    price: usize,
    hp: i32,
    hp_regen: i32,
    defence: i32,
    skill_cooldown_mult: i32,
    effect_max_distance: usize,
    effect_hp_percent_threshold: f64,
    effect_damaged_reduce: usize,
    effect_bonus_hp_percent_of_damage: f64,
    // Non-vital stats (internals)
    worthy: Option<Worthy>,
    choose_in: usize,
}

impl KnightsVow {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "knights_vow",
                &["glacial_buckler"],
                &["radiant_knights_vow"],
            ),
            price: 700,
            hp: 200,
            hp_regen: 2,
            defence: 30,
            skill_cooldown_mult: 10,
            effect_max_distance: 125,
            effect_hp_percent_threshold: 30.0,
            effect_damaged_reduce: 14,
            effect_bonus_hp_percent_of_damage: 12.0,
            // Non-vital stats (internals)
            worthy: None,
            choose_in: 0,
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_knights_vow", &["knights_vow"]),
            price: 950,
            hp: 350,
            hp_regen: 3,
            defence: 50,
            skill_cooldown_mult: 15,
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
                hp_regen,
                defence,
                skill_cooldown_mult,
                effect_max_distance,
                effect_hp_percent_threshold,
                effect_damaged_reduce,
                effect_bonus_hp_percent_of_damage
            ]
        );
        self
    }

    // The living allied champion in range with the most Attack Damage or Ability
    // Power, as (player, entity). One another carrier holds is passed over.
    fn choose(&self, ctx: &StableSim<'_>, carrier: usize, team: usize) -> Option<(usize, usize)> {
        let held = self.worthy.as_ref().map(|worthy| worthy.entity);
        let mut best: Option<(usize, usize, usize)> = None;
        for index in 0..ctx.player_count() {
            let Some(player_ref) = ctx.player_at(index) else {
                continue;
            };
            let Some(ally_ref) = player_ref.champion() else {
                continue;
            };
            let id = ally_ref.id();
            if id == carrier
                || !ally_ref.is_alive()
                || ally_ref.team() != team
                || !self.in_reach(ctx, carrier, id)
                || (held != Some(id) && has_buff(&ally_ref, WORTHY_BUFF))
            {
                continue;
            }
            let stat = ally_ref.stat();
            let power = stat.attack.max(stat.magic_power);
            if best.is_none_or(|(most, _, _)| power > most) {
                best = Some((power, player_ref.id(), id));
            }
        }
        best.map(|(_, player, entity)| (player, entity))
    }

    fn in_reach(&self, ctx: &StableSim<'_>, carrier: usize, ally: usize) -> bool {
        let reach = sized_range(ctx, carrier, self.effect_max_distance);
        ctx.distance_sq(carrier, ally) <= reach * reach
    }

    fn release(&mut self, ctx: &mut StableSim<'_>) {
        if let Some(worthy) = self.worthy.take() {
            if worthy.shared.is_some() {
                ctx.entity_remove_buff(worthy.entity, WORTHY_BUFF);
            }
        }
    }

    fn pledge(&mut self, ctx: &mut StableSim<'_>, carrier: usize, team: usize) {
        let chosen = self.choose(ctx, carrier, team);
        if chosen.map(|(_, entity)| entity) == self.worthy.as_ref().map(|worthy| worthy.entity) {
            return;
        }
        self.release(ctx);
        let Some((player, entity)) = chosen else {
            return;
        };
        let Some(hp) = ctx.get_entity(entity).map(|ally_ref| ally_ref.hp().0) else {
            return;
        };
        self.worthy = Some(Worthy {
            player,
            entity,
            hp,
            shared: None,
            dealt: damage_dealt(ctx, player),
            dealt_in: DEALT_TICKS,
            enemies: enemy_health(ctx, team),
            enemies_lost: 0,
        });
    }

    fn sacrifice(&self, ctx: &mut StableSim<'_>, worthy: &mut Worthy, carrier: usize) {
        let Some(ally_hp) = ctx
            .get_entity(worthy.entity)
            .map(|ally_ref| ally_ref.hp().0)
        else {
            return;
        };
        let lost = worthy.hp.saturating_sub(ally_hp);
        worthy.hp = ally_hp;
        let Some((hp, max_hp)) = ctx.get_entity(carrier).map(|carrier_ref| carrier_ref.hp()) else {
            return;
        };

        let floor = percent_of(max_hp, self.effect_hp_percent_threshold);
        let share = self.effect_damaged_reduce.min(90);
        if worthy.shared.is_some() && lost > 0 {
            // The ally lost what was left after the reduction. Taken off the
            // carrier's health directly: it is no hit, so it sets off nothing,
            // and it never takes them under the threshold.
            let redirected = (lost * share / (100 - share)).min(hp.saturating_sub(floor));
            if redirected > 0 {
                ctx.entity_set_hp(carrier, hp - redirected);
            }
        }

        if share == 0 || hp <= floor {
            if worthy.shared.take().is_some() {
                ctx.entity_remove_buff(worthy.entity, WORTHY_BUFF);
            }
            return;
        }
        worthy.shared = match worthy.shared {
            Some(left) if left > 0 => Some(left - 1),
            _ => {
                ctx.add_buff(
                    worthy.entity,
                    &BuffV1 {
                        damaged_reduce: share,
                        ..BuffV1::timed(WORTHY_BUFF, BUFF_REFRESH_DURATION_TICKS)
                    },
                );
                Some(BUFF_REFRESH_PERIOD_TICKS)
            }
        };
    }

    fn share_of_damage(
        &self,
        ctx: &mut StableSim<'_>,
        worthy: &mut Worthy,
        carrier: usize,
        team: usize,
    ) {
        let now = enemy_health(ctx, team);
        for &(id, hp) in &now {
            if let Some(&(_, before)) = worthy.enemies.iter().find(|&&(known, _)| known == id) {
                worthy.enemies_lost += before.saturating_sub(hp);
            }
        }
        worthy.enemies = now;

        worthy.dealt_in = worthy.dealt_in.saturating_sub(1);
        if worthy.dealt_in > 0 {
            return;
        }
        worthy.dealt_in = DEALT_TICKS;
        let total = damage_dealt(ctx, worthy.player);
        let dealt = match (worthy.dealt, total) {
            (Some(before), Some(total)) => total.saturating_sub(before) as usize,
            _ => 0,
        };
        worthy.dealt = total;
        let dealt = dealt.min(std::mem::take(&mut worthy.enemies_lost));
        let heal = percent_of(dealt, self.effect_bonus_hp_percent_of_damage);
        if heal > 0 {
            // A share of damage dealt, like lifesteal, which Heal and Shield
            // Power leaves alone.
            heal_shield_power::unraised(|| ctx.heal(carrier, carrier, heal));
        }
    }
}

impl Default for KnightsVow {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for KnightsVow {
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
            hp_regen: self.hp_regen,
            defence: self.defence,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    fn on_spawn(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        self.release(ctx);
        // Teammates' Vows choose on different ticks, so that neither takes an ally
        // whose mark from the other does not show yet.
        self.choose_in = player % 5 * 6;
    }

    fn on_dead(&mut self, ctx: &mut StableSim<'_>, _player: usize) {
        self.release(ctx);
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        let Some((carrier, team)) = ctx
            .get_player(player)
            .and_then(|player_ref| player_ref.champion())
            .filter(|champion_ref| champion_ref.is_alive())
            .map(|champion_ref| (champion_ref.id(), champion_ref.team()))
        else {
            self.release(ctx);
            return;
        };

        let tethered = self.worthy.as_ref().is_some_and(|worthy| {
            ctx.get_entity(worthy.entity)
                .is_some_and(|ally_ref| ally_ref.is_alive())
                && self.in_reach(ctx, carrier, worthy.entity)
        });
        if !tethered {
            self.release(ctx);
        }
        if self.choose_in == 0 {
            self.choose_in = CHOOSE_TICKS;
            self.pledge(ctx, carrier, team);
        }
        self.choose_in -= 1;

        if let Some(mut worthy) = self.worthy.take() {
            self.sacrifice(ctx, &mut worthy, carrier);
            self.share_of_damage(ctx, &mut worthy, carrier, team);
            self.worthy = Some(worthy);
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Hp,
            ItemTagV1::HpRegen,
            ItemTagV1::Defense,
            ItemTagV1::CooltimeReduce,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Support
    }
}
