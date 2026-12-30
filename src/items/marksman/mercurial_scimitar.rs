use mod_api_stable::*;

use crate::config::ItemConfig;
use crate::{apply_config, item_cooldowns, refresh_buff, ticks, Elapsed, ItemMeta};

// One name for both tiers: a champion holds one Scimitar at a time.
const HASTE_BUFF: &str = "mercurial_scimitar_haste";
// The cleanse Mikael's Blessing shows.
const CLEANSE_EFFECT: &str = "riot_mikaels_purify";

// Quicksilver: crowd control on the carrier is taken off at once and they gain
// movement speed. An active in League; here it goes off by itself whenever it is
// ready.
#[derive(Clone, Debug)]
pub struct MercurialScimitar {
    meta: ItemMeta,
    price: usize,
    attack: i32,
    magic_resistance: i32,
    vamp: i32,
    effect_move_speed_mult: i32,
    effect_duration_seconds: f64,
    effect_cooldown_seconds: f64,
    // Non-vital stats (internals)
    quicksilver_cooldown: usize,
    clock: Elapsed,
}

impl MercurialScimitar {
    pub fn base() -> Self {
        Self {
            meta: ItemMeta::base(
                "mercurial_scimitar",
                &["ruinous_blade"],
                &["radiant_mercurial_scimitar"],
            ),
            price: 750,
            attack: 35,
            magic_resistance: 30,
            vamp: 5,
            effect_move_speed_mult: 30,
            effect_duration_seconds: 2.0,
            effect_cooldown_seconds: 90.0,
            // Non-vital stats (internals)
            quicksilver_cooldown: 0,
            clock: Elapsed::default(),
        }
    }

    pub fn radiant() -> Self {
        Self {
            meta: ItemMeta::radiant("radiant_mercurial_scimitar", &["mercurial_scimitar"]),
            price: 1050,
            attack: 50,
            magic_resistance: 45,
            vamp: 10,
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
                vamp,
                effect_move_speed_mult,
                effect_duration_seconds,
                effect_cooldown_seconds
            ]
        );
        self
    }

    fn quicksilver(&mut self, ctx: &mut StableSim<'_>, player: usize) {
        // `Animation` is the carrier's own wind-up, not crowd control.
        let Some(carrier) = ctx
            .get_player(player)
            .and_then(|player_ref| player_ref.champion())
            .filter(|champion_ref| {
                champion_ref.is_alive()
                    && (0..champion_ref.cc_count())
                        .filter_map(|index| champion_ref.cc_at(index))
                        .any(|cc| cc.kind != CcKindV1::Animation.code())
            })
            .map(|champion_ref| champion_ref.id())
        else {
            return;
        };

        ctx.entity_clear_cc(carrier);
        ctx.play_view_effect(
            CLEANSE_EFFECT,
            carrier,
            &InputTargetV1::target(carrier),
            0,
            0,
            0,
        );
        refresh_buff(
            ctx,
            carrier,
            HASTE_BUFF,
            &BuffV1 {
                move_speed_mult: self.effect_move_speed_mult,
                ..BuffV1::timed(HASTE_BUFF, ticks(self.effect_duration_seconds))
            },
        );
        self.quicksilver_cooldown = ticks(self.effect_cooldown_seconds);
    }
}

impl Default for MercurialScimitar {
    fn default() -> Self {
        Self::base()
    }
}

impl StableItem for MercurialScimitar {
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
            vamp: self.vamp,
            ..Default::default()
        }
    }

    fn update(&mut self, ctx: &mut StableSim<'_>, _rng_seed: u64, player: usize) {
        // By the time gone by, not by one, so the cooldown runs through a death.
        let gone = self.clock.since_last(ctx);
        self.quicksilver_cooldown = self.quicksilver_cooldown.saturating_sub(gone);
        item_cooldowns::note_lasting(ctx, player, self.meta.key, || self.quicksilver_cooldown);
        if self.quicksilver_cooldown == 0 {
            self.quicksilver(ctx, player);
        }
    }

    fn tags(&self) -> Vec<ItemTagV1> {
        vec![
            ItemTagV1::Ad,
            ItemTagV1::MagicResistance,
            ItemTagV1::Vamp,
            ItemTagV1::MoveSpeed,
        ]
    }

    fn category(&self) -> ItemCategoryV1 {
        ItemCategoryV1::Ad
    }
}
