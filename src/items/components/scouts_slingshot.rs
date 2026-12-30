use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{apply_config, item_cooldowns, ticks, BuffMarks, ProcQueue};

const COOLDOWN_BUFF: &str = "scouts_slingshot_cooldown";

#[derive(Clone, Debug)]
pub struct ScoutsSlingshot {
    price: usize,
    attack_speed_mult: i32,
    effect_bonus_flat_damage: usize,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    cooldown: BuffMarks,
    procs: ProcQueue,
}

impl Default for ScoutsSlingshot {
    fn default() -> Self {
        Self {
            price: 400,
            attack_speed_mult: 25,
            effect_bonus_flat_damage: 40,
            effect_cooldown_seconds: 20.0,
            // Non-vital stats (internals)
            cooldown: BuffMarks::default(),
            procs: ProcQueue::new(),
        }
    }
}

impl ScoutsSlingshot {
    pub fn with_config(cfg: &ItemConfig) -> Self {
        let mut item = Self::default();
        apply_config!(
            item,
            cfg,
            [
                price,
                attack_speed_mult,
                effect_bonus_flat_damage,
                effect_cooldown_seconds
            ]
        );
        item
    }
}

impl StableItem for ScoutsSlingshot {
    fn clone_box(&self) -> Box<dyn StableItem> {
        Box::new(self.clone())
    }

    fn key(&self) -> String {
        "scouts_slingshot".to_string()
    }

    fn icon(&self) -> String {
        "scouts_slingshot".to_string()
    }

    fn price(&self) -> usize {
        self.price
    }

    fn tier(&self) -> usize {
        2
    }

    fn previous_tier(&self) -> Vec<String> {
        vec!["wind_dagger".to_string()]
    }

    fn next_tier(&self) -> Vec<String> {
        vec![
            "diamond_tipped_spear".to_string(),
            "guinsoos_rageblade".to_string(),
            "mirage_blade".to_string(),
            "kraken_slayer".to_string(),
            "wits_end".to_string(),
            "experimental_hexplate".to_string(),
            "terminus".to_string(),
            "fiendhunter_bolts".to_string(),
            "runaans_hurricane".to_string(),
            "statikk_shiv".to_string(),
            "navori_flickerblade".to_string(),
            "rapid_firecannon".to_string(),
        ]
    }

    fn stat(&self) -> BuffV1 {
        BuffV1 {
            attack_speed_mult: self.attack_speed_mult,
            ..Default::default()
        }
    }

    fn on_attack(
        &mut self,
        ctx: &mut StableSim<'_>,
        caster: usize,
        target: usize,
        _damage: &mut usize,
        _damage_type: DamageTypeV1,
        _attack_type: AttackTypeV1,
        _is_crit: bool,
    ) {
        // Damaging an enemy champion deals 40 bonus magic damage (20 second cooldown).
        let Some(target_ref) = ctx.get_entity(target) else {
            return;
        };
        if !target_ref.is_champion() {
            return;
        }

        // Its own damage comes back through here a few ticks later, before the
        // cooldown's buff can be seen.
        let is_cooldown_ticking = self.cooldown.holds(ctx, caster, COOLDOWN_BUFF);

        if !is_cooldown_ticking {
            self.cooldown.add(
                ctx,
                caster,
                &BuffV1::timed(COOLDOWN_BUFF, ticks(self.effect_cooldown_seconds)),
            );
            self.procs
                .push_magic(ctx, target, self.effect_bonus_flat_damage);
        }
    }

    fn on_spawn(&mut self, _ctx: &mut StableSim<'_>, _player: usize) {
        self.procs.clear();
    }

    // Lands the on-hit damage whose delay has run out.
    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        item_cooldowns::note(ctx, player, "scouts_slingshot", || {
            item_cooldowns::buff_left(ctx, player, COOLDOWN_BUFF)
        });
        self.procs.update(ctx, player);
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![ItemTagV1::AttackSpeed]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::AttackSpeed
    }
}
