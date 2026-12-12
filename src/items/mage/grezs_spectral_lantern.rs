use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{
    apply_config, champion_of, heal_shield_power, is_monster, item_counts, percent_of,
    upgrade_carry, ItemMeta, JungleKills, ProcQueue,
};

// The upgrade line the drained power is noted under (`crate::upgrade_carry`),
// so it follows the carrier into the Radiant item.
const BASE_KEY: &str = "grezs_spectral_lantern";

#[derive(Clone, Debug)]
pub struct GrezsSpectralLantern {
    meta: ItemMeta,
    spirit_drain_buff: &'static str,
    price: usize,
    hp: i32,
    magic_power: i32,
    skill_cooldown_mult: i32,
    effect_stack_magic_power: i32,
    effect_max_stacks: usize,
    effect_percent_bonus_damage: f64,
    effect_bonus_hp_percent_of_damage: f64,
    // Non-vital stats (internals)
    // The Ability Power Spirit Drain has banked: power rather than a stack count,
    // so it carries into the Radiant as is even where the tiers pay differently
    // for a stack.
    drained_power: usize,
    // The power last noted for an upgrade to take over.
    noted_power: usize,
    // Whether this instance has taken over the power of the item it replaced.
    inherited: bool,
    procs: ProcQueue,
    // Monster kills, which `on_kill` never sees.
    jungle_kills: JungleKills,
}

impl GrezsSpectralLantern {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(BASE_KEY, &["spirit_stone"], &["radiant_grezs_spectral_lantern"]),
            spirit_drain_buff: "grezs_spectral_lantern_spirit_drain",
            price: 700,
            hp: 250,
            magic_power: 30,
            skill_cooldown_mult: 10,
            effect_stack_magic_power: 1,
            effect_max_stacks: 20,
            effect_percent_bonus_damage: 20.0,
            effect_bonus_hp_percent_of_damage: 4.0,
            // Non-vital stats (internals)
            drained_power: 0,
            noted_power: 0,
            inherited: false,
            procs: ProcQueue::new(),
            jungle_kills: JungleKills::default(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_grezs_spectral_lantern", &[BASE_KEY]),
            price: 1000,
            hp: 300,
            magic_power: 60,
            skill_cooldown_mult: 10,
            effect_stack_magic_power: 1,
            effect_max_stacks: 40,
            effect_percent_bonus_damage: 30.0,
            effect_bonus_hp_percent_of_damage: 6.0,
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
                magic_power,
                skill_cooldown_mult,
                effect_stack_magic_power,
                effect_max_stacks,
                effect_percent_bonus_damage,
                effect_bonus_hp_percent_of_damage
            ]
        );
        self
    }

    // The most Ability Power Spirit Drain banks: the tooltip's "up to".
    fn power_cap(&self) -> usize {
        self.effect_stack_magic_power.max(0) as usize * self.effect_max_stacks
    }

    // Spirit Drain: one permanent Ability Power step, the last cut to what the
    // cap leaves (39 with a step of 2 goes to 40). The buff carries the step,
    // since same-name buffs stack: one `spirit_drain` per takedown.
    fn drain(&mut self, ctx: &mut StableSim<'_>, entity: usize) {
        let room = self.power_cap().saturating_sub(self.drained_power);
        let step = (self.effect_stack_magic_power.max(0) as usize).min(room);
        if step == 0 {
            return;
        }
        self.drained_power += step;
        ctx.add_buff(
            entity,
            &BuffV1 {
                magic_power: step as i32,
                ..BuffV1::named(self.spirit_drain_buff)
            },
        );
    }

    // Keeps the drained power where an upgrade can find it: the Radiant
    // instance takes it over once, clamped to its own ceiling. The power this
    // life is already on the champion as `spirit_drain` buffs, re-applied from
    // the total on respawn.
    fn carry_power(&mut self, ctx: &StableSim<'_>, player: usize) {
        if !std::mem::replace(&mut self.inherited, true) && self.meta.upgrades_from(BASE_KEY) {
            if let Some((_, power)) = upgrade_carry::latest(BASE_KEY, ctx, player) {
                let power = (power as usize).min(self.power_cap());
                self.drained_power = self.drained_power.max(power);
                self.noted_power = self.drained_power;
            }
        }
        if self.drained_power != self.noted_power {
            self.noted_power = self.drained_power;
            upgrade_carry::note(BASE_KEY, ctx, player, self.drained_power as u64);
        }
    }
}

impl Default for GrezsSpectralLantern {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for GrezsSpectralLantern {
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
            magic_power: self.magic_power,
            skill_cooldown_mult: self.skill_cooldown_mult,
            ..Default::default()
        }
    }

    // Spirit Drain is permanent, so the Ability Power earned so far is
    // re-applied each spawn from the banked total.
    fn on_spawn(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        // Ahead of the early return below: a proc left over from the last
        // fight has to go whether or not any power has been drained yet.
        self.procs.clear();
        self.carry_power(ctx, player);

        if self.drained_power == 0 {
            return;
        }
        let Some(player_ref) = ctx.get_player(player) else {
            return;
        };
        let Some(champion_ref) = player_ref.champion() else {
            return;
        };
        let champion_id = champion_ref.id();
        // Same-name buffs stack and this carries the whole banked total, so the
        // previous life's copies are removed first, or every respawn would add
        // another total past the cap.
        ctx.entity_remove_buff(champion_id, self.spirit_drain_buff);
        ctx.add_buff(
            champion_id,
            &BuffV1 {
                magic_power: self.drained_power as i32,
                ..BuffV1::named(self.spirit_drain_buff)
            },
        );
    }

    // Butcher. `on_attack` covers auto-attacks and skills alike, which is what
    // "your damage dealt" means here, and the heal is taken off the whole hit,
    // bonus included, so the two halves of the passive read as one effect.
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
        // The bonus is dealt through the engine, so it comes back around as an
        // `Item` hit. Without this it would butcher itself, forever.
        if attack_type == AttackTypeV1::Item {
            return;
        }
        let Some(target_ref) = ctx.get_entity(target) else {
            return;
        };
        if !is_monster(&target_ref) {
            return;
        }

        let bonus = percent_of(*damage, self.effect_percent_bonus_damage);
        let heal = percent_of(*damage + bonus, self.effect_bonus_hp_percent_of_damage);

        // The heal is taken off the whole hit and lands with it; only the
        // bonus damage waits, so it reads as its own number on the monster.
        self.procs.push_magic(ctx, target, bonus);
        // Sustain, not a cast heal: Heal and Shield Power leaves it alone.
        heal_shield_power::unraised(|| ctx.heal(caster, caster, heal));
    }

    // Drains for each monster killed (`JungleKills`: the host calls an item's
    // `on_kill` for champion kills only), and lands the Butcher bonus whose
    // delay has run out.
    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        let kills = self.jungle_kills.take(ctx, player);
        if kills > 0 {
            if let Some(champion) = champion_of(ctx, player) {
                for _ in 0..kills {
                    self.drain(ctx, champion);
                }
            }
        }
        self.carry_power(ctx, player);
        // The Ability Power drained, for the number on the item's icon.
        item_counts::note(ctx, player, self.meta.key, self.drained_power as u64);
        self.procs.update(ctx, player);
    }

    fn on_kill(
        &mut self,
        ctx: &mut StableSim<'_>,
        _rng_seed: u64,
        _player: usize,
        entity: usize,
        victim: usize,
    ) {
        // Champion kills drain here; monster kills in `update`.
        if ctx
            .get_entity(victim)
            .is_some_and(|victim_ref| victim_ref.is_champion())
        {
            self.drain(ctx, entity);
        }
    }

    fn on_assist(&mut self, ctx: &mut StableSim<'_>, _player: usize, entity: usize) {
        self.drain(ctx, entity);
    }

    // Drained power survives the Radiant upgrade, clamped to the successor's
    // cap. The host (0.6.2) never calls these two (`crate::upgrade_carry`);
    // `carry_power` does the carrying.
    fn on_upgrade(&mut self, next_key: &str) -> u64 {
        if self.meta.upgrades_to(next_key) {
            self.drained_power as u64
        } else {
            0
        }
    }

    fn on_upgraded_from(&mut self, prev_key: &str, carry: u64) {
        if self.meta.upgrades_from(prev_key) {
            self.drained_power = (carry as usize).min(self.power_cap());
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::Hp, ItemTagV1::Ap, ItemTagV1::CooltimeReduce]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Magic
    }
}
