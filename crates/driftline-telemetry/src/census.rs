//! The per-tile census and its retention policy (design doc section 4.6).

use crate::TelemetryConfig;
use crate::tier::Tier;
use driftline_core::Tile;
use std::collections::BTreeMap;

/// How many organisms of one genotype one tile held at one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CensusRow {
    /// Tick of the sample.
    pub tick: u64,
    /// Tile, in `TileId` order.
    pub tile: u16,
    /// Genotype id.
    pub genotype: u32,
    /// Tier the count is in.
    pub tier: Tier,
    /// Organisms; never 0.
    pub count: u32,
}

/// Rows for `tick`: per tile in order, one row per genotype present in ascending id order.
///
/// # Panics
/// If there are more than `u16::MAX + 1` tiles.
#[must_use]
pub fn sample(tick: u64, tiles: &[Tile]) -> Vec<CensusRow> {
    let mut rows = Vec::new();
    for (index, tile) in tiles.iter().enumerate() {
        let mut counts: BTreeMap<u32, u32> = BTreeMap::new();
        for i in 0..tile.organisms.len() {
            *counts.entry(tile.organisms.get(i).genotype).or_default() += 1;
        }
        let tile = u16::try_from(index).expect("tile index fits u16");
        rows.extend(counts.into_iter().map(|(genotype, count)| CensusRow {
            tick,
            tile,
            genotype,
            tier: Tier::Micro,
            count,
        }));
    }
    rows
}

/// Applies the retention policy as of tick `now`: rows of the latest `hot_ticks` ticks
/// (`now - hot_ticks < tick <= now`) are kept as they are; older rows are reduced to the
/// last sample of each `macro_ticks`-long window. Row order is kept.
#[must_use]
pub fn compact(rows: Vec<CensusRow>, now: u64, config: &TelemetryConfig) -> Vec<CensusRow> {
    let hot_from = now.saturating_sub(config.hot_ticks);
    let window = config.macro_ticks.max(1);
    let mut last_in_window: BTreeMap<u64, u64> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.tick <= hot_from) {
        let last = last_in_window.entry(r.tick / window).or_default();
        *last = (*last).max(r.tick);
    }
    rows.into_iter()
        .filter(|r| r.tick > hot_from || last_in_window[&(r.tick / window)] == r.tick)
        .collect()
}
