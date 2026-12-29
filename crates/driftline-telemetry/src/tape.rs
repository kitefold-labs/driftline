//! The demographic tape: a permanent, append-only record of how each tile's population
//! changed, one row per `(tick, tile, tier)` (design doc section 4.6).
//!
//! # Columns
//!
//! Each row holds eight counters: asexual births, sexual births, deaths, migrations in,
//! migrations out, promotions out (Micro cells consumed), promotions in (Meso organisms
//! created) and abiogenesis (new Micro organisms from inorganic matter). A row whose
//! counters are all zero is never stored.
//!
//! # Replay
//!
//! [`DemographicTape::population`] folds a tile's rows up to a tick onto its founder count:
//!
//! - Micro: `+asexual +sexual +migrations_in +abiogenesis -migrations_out -deaths -promotions_out`
//! - Meso: `+asexual +sexual +migrations_in +promotions_in -migrations_out -deaths`
//!
//! Founders are not births, so the tape never records them; the caller passes the count a
//! tile started with.
//!
//! # Never pruned
//!
//! The tape has no API that removes or changes a row. The census retention of the telemetry
//! config (`hot_ticks`, `macro_ticks`) applies to the census only, never to the tape.
//!
//! The tape is telemetry, not world state: it is not hashed or checkpointed, and a replay
//! rebuilds it through the birth hook.

use driftline_core::BirthRecord;

use crate::tier::Tier;

/// The eight per-row counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Births from one parent.
    pub asexual_births: u32,
    /// Births from two parents.
    pub sexual_births: u32,
    /// Organisms that died.
    pub deaths: u32,
    /// Organisms that arrived from another tile.
    pub migrations_in: u32,
    /// Organisms that left for another tile.
    pub migrations_out: u32,
    /// Micro cells consumed by promotion to Meso.
    pub promotions_out: u32,
    /// Meso organisms created by promotion.
    pub promotions_in: u32,
    /// Micro organisms that arose from inorganic matter.
    pub abiogenesis: u32,
}

impl Counts {
    /// Whether every counter is zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        *self == Self::default()
    }
}

/// One stored row: the counters of one tile and tier in one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapeRow {
    /// The tick the changes happened in.
    pub tick: u64,
    /// Index of the tile in `TileId` order.
    pub tile: u16,
    /// The population tier the counters are for.
    pub tier: Tier,
    /// The counters; never all zero.
    pub counts: Counts,
}

impl TapeRow {
    fn key(&self) -> (u64, u16, Tier) {
        (self.tick, self.tile, self.tier)
    }
}

/// Why the tape rejected a record or a replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapeError {
    /// A row's `(tick, tile, tier)` was not strictly after the last stored row's.
    OutOfOrder,
    /// A replayed population would go below zero: a producer counted wrongly.
    Underflow,
    /// A replayed population or a counter overflowed.
    Overflow,
}

impl std::fmt::Display for TapeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::OutOfOrder => "tape row is not after the previous row",
            Self::Underflow => "replayed population went below zero",
            Self::Overflow => "tape counter or population overflowed",
        })
    }
}

impl std::error::Error for TapeError {}

/// The permanent tape. Rows are sorted by `(tick, tile, tier)` and unique.
///
/// shortcut: held in memory only. At 30 ticks/s and 162 tiles the design doc (section 4.6)
/// puts the volume near 30 GB a day; upgrade when the Parquet sink exists.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DemographicTape {
    rows: Vec<TapeRow>,
}

impl DemographicTape {
    /// An empty tape.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a row. All-zero `counts` add nothing.
    ///
    /// # Errors
    ///
    /// [`TapeError::OutOfOrder`] if the key is not strictly after the last row's.
    pub fn record(
        &mut self,
        tick: u64,
        tile: u16,
        tier: Tier,
        counts: Counts,
    ) -> Result<(), TapeError> {
        let row = TapeRow {
            tick,
            tile,
            tier,
            counts,
        };
        if self.rows.last().is_some_and(|last| row.key() <= last.key()) {
            return Err(TapeError::OutOfOrder);
        }
        if !counts.is_zero() {
            self.rows.push(row);
        }
        Ok(())
    }

    /// Every stored row, in order.
    #[must_use]
    pub fn rows(&self) -> &[TapeRow] {
        &self.rows
    }

    /// The population of `tile` in `tier` after tick `up_to_tick`, starting from `initial`
    /// organisms at tick 0 (see the module docs for the formula).
    ///
    /// # Errors
    ///
    /// [`TapeError::Underflow`] or [`TapeError::Overflow`] if the rows do not make a
    /// valid history.
    pub fn population(
        &self,
        tier: Tier,
        tile: u16,
        initial: u64,
        up_to_tick: u64,
    ) -> Result<u64, TapeError> {
        let end = self.rows.partition_point(|r| r.tick <= up_to_tick);
        let mut pop = initial;
        for row in self.rows[..end]
            .iter()
            .filter(|r| r.tile == tile && r.tier == tier)
        {
            let c = &row.counts;
            let created = match tier {
                Tier::Micro => c.abiogenesis,
                Tier::Meso => c.promotions_in,
            };
            let removed = match tier {
                Tier::Micro => u64::from(c.promotions_out),
                Tier::Meso => 0,
            };
            // Gains are applied before losses: a row does not say the order inside a tick.
            for gain in [c.asexual_births, c.sexual_births, c.migrations_in, created] {
                pop = pop
                    .checked_add(u64::from(gain))
                    .ok_or(TapeError::Overflow)?;
            }
            for loss in [u64::from(c.migrations_out), u64::from(c.deaths), removed] {
                pop = pop.checked_sub(loss).ok_or(TapeError::Underflow)?;
            }
        }
        Ok(pop)
    }
}

/// Fills a tape from the birth hook: one Micro row per `(tick, tile)` that had births.
///
/// Pass [`TapeRecorder::observe`] to `World::step_observed`, then call
/// [`TapeRecorder::finish`] to flush the last group and take the tape.
#[derive(Debug, Default)]
pub struct TapeRecorder {
    tape: DemographicTape,
    /// The `(tick, tile)` group being counted and its births so far.
    open: Option<(u64, u16, Counts)>,
    error: Option<TapeError>,
}

impl TapeRecorder {
    /// A recorder with an empty tape.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts one birth, as sexual if it has a second parent. Births arrive in commit
    /// order, so a group ends when the tick or tile changes.
    pub fn observe(&mut self, tick: u64, record: &BirthRecord<'_>) {
        if !matches!(self.open, Some((t, tile, _)) if t == tick && tile == record.tile) {
            self.flush();
        }
        let (_, _, counts) = self
            .open
            .get_or_insert((tick, record.tile, Counts::default()));
        let births = if record.parent_b.is_some() {
            &mut counts.sexual_births
        } else {
            &mut counts.asexual_births
        };
        match births.checked_add(1) {
            Some(next) => *births = next,
            None => self.error = self.error.or(Some(TapeError::Overflow)),
        }
    }

    fn flush(&mut self) {
        if let Some((tick, tile, counts)) = self.open.take()
            && let Err(e) = self.tape.record(tick, tile, Tier::Micro, counts)
        {
            self.error = self.error.or(Some(e));
        }
    }

    /// Flushes the last group and returns the tape.
    ///
    /// # Errors
    ///
    /// The first error hit while recording: births arrived out of order, or a count
    /// overflowed.
    pub fn finish(mut self) -> Result<DemographicTape, TapeError> {
        self.flush();
        self.error.map_or(Ok(self.tape), Err)
    }
}
