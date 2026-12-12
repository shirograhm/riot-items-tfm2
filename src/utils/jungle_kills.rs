//! The monsters an item's carrier kills, counted off the player's jungle CS.
//!
//! The host calls an item's `on_kill` for champion kills only (the SDK:
//! "`on_kill` stays champion kills only"); camp kills reach champion passives
//! alone, through `on_unit_kill`, which items do not have. So an item that
//! grows on monster kills reads the player's `cs_jungle` statistic from its
//! `update` ([`JungleKills::take`]) and counts what it has gained.

use mod_api_stable::StableSim;
use serde_json::Value;

// Sim ticks between two reads of the statistic: four a second.
const READ_EVERY: usize = 15;

#[derive(Clone, Debug, Default)]
pub(crate) struct JungleKills {
    // The player's jungle CS at the last read; `None` before the first.
    seen: Option<u64>,
}

impl JungleKills {
    // The monsters `player` has killed since the last call. The first read
    // only takes the count as it stands, so camps taken before the item was
    // bought never count. A carrier who dies straight after a kill has it
    // counted on respawn, since `update` skips dead carriers.
    pub(crate) fn take(&mut self, ctx: &StableSim<'_>, player: usize) -> u64 {
        if self.seen.is_some() && ctx.tick() % READ_EVERY != 0 {
            return 0;
        }
        let Some(now) = jungle_cs(ctx, player) else {
            return 0;
        };
        let gained = self.seen.map_or(0, |seen| now.saturating_sub(seen));
        self.seen = Some(now);
        gained
    }
}

// The champion entity `player` plays: where an item's buffs go when it acts
// from `update`, which is handed only the player.
pub(crate) fn champion_of(ctx: &StableSim<'_>, player: usize) -> Option<usize> {
    ctx.get_player(player)?.champion().map(|champion| champion.id())
}

// The player's jungle CS this match: the field on its own, or read out of the
// whole statistics document where the host takes no field path.
fn jungle_cs(ctx: &StableSim<'_>, player: usize) -> Option<u64> {
    let player_ref = ctx.get_player(player)?;
    if let Some(cs) = player_ref
        .statistics_json("cs_jungle")
        .and_then(|json| serde_json::from_str::<Value>(&json).ok())
        .as_ref()
        .and_then(count)
    {
        return Some(cs);
    }
    let json = player_ref.statistics_json("")?;
    let doc: Value = serde_json::from_str(&json).ok()?;
    count(doc.get("cs_jungle")?)
}

fn count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_f64().filter(|cs| *cs >= 0.0).map(|cs| cs.round() as u64))
}
