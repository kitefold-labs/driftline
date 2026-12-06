//! The matter ledgers and the energy budget (design doc section 4.2).
//!
//! `Reservoirs` is the book: one amount per element for each term of the matter equation.
//! `Ledger::transfer` is the only code that moves matter between reservoirs. It debits and
//! credits one amount and records it as a `Flux`. `Ledger::check` then compares the book with
//! the state it describes (the `MicroPatch` and the `Organisms`) and with the totals fixed at
//! world creation, and checks the energy equation.
//!
//! Encodings are little-endian and fixed-width, with no padding. `Reservoirs`: a `u32` value
//! count, then every amount as an `i64` raw, reservoir by reservoir, each as C, N, P.
//! `Ledger`: the tick as a `u64`; the C, N, P totals, `E_0`, `E_in` and `E_heat` as `i64`
//! raws; `e_c` as an `i64` (whole units, not a raw); a `u32` flux count; then per flux one
//! byte each for the element, the source and the destination, and the amount as an `i64`
//! raw.

use std::fmt;

use crate::index::idx;
use crate::micro::{Element, Pool};
use crate::{Fx, MicroPatch, Organism, Organisms, Wide};

/// A term of the matter equation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reservoir {
    /// The global atmosphere.
    Atmosphere,
    /// The tiles' boundary-layer gas pools.
    BoundaryLayers,
    /// The crust.
    Crust,
    /// The chemical grid: inorganic plus detritus.
    Grid,
    /// The stores of living organisms.
    Organisms,
    /// Organisms in transit between tiles.
    MigrationBuffers,
    /// Where perturbation and infall matter comes from.
    Exogenous,
}

impl Reservoir {
    /// Every reservoir, in encoding order.
    pub const ALL: [Self; 7] = [
        Self::Atmosphere,
        Self::BoundaryLayers,
        Self::Crust,
        Self::Grid,
        Self::Organisms,
        Self::MigrationBuffers,
        Self::Exogenous,
    ];

    fn ordinal(self) -> u32 {
        match self {
            Self::Atmosphere => 0,
            Self::BoundaryLayers => 1,
            Self::Crust => 2,
            Self::Grid => 3,
            Self::Organisms => 4,
            Self::MigrationBuffers => 5,
            Self::Exogenous => 6,
        }
    }
}

/// Amounts in `Reservoirs`: seven reservoirs times three elements.
const AMOUNTS: u32 = 21;

/// Why `Ledger::transfer` or an energy entry was rejected. Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    /// The amount is negative.
    Negative,
    /// The source holds less than the amount.
    Overdraw,
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Negative => "a transferred amount cannot be negative",
            Self::Overdraw => "the source holds less than the transferred amount",
        })
    }
}

impl std::error::Error for TransferError {}

/// Why `Reservoirs::decode` or `Ledger::decode` rejected its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// The input is too short, too long or not a whole number of fluxes.
    Length,
    /// The count prefix does not match the values that follow.
    Prefix,
    /// A flux names an element or reservoir that does not exist.
    Tag,
    /// An amount is negative.
    Negative,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "ledger bytes have the wrong length",
            Self::Prefix => "ledger count prefix is wrong",
            Self::Tag => "ledger flux names an unknown element or reservoir",
            Self::Negative => "ledger holds a negative amount",
        })
    }
}

impl std::error::Error for DecodeError {}

/// Which conservation equation `Ledger::check` found out of balance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drifted {
    /// The reservoirs of this element no longer sum to its world total.
    Total(Element),
    /// The book amount of this reservoir differs from the state it describes.
    Reservoir(Reservoir, Element),
    /// The energy equation. If `E_0 + E_in - E_heat` is beyond what `Wide` can hold, the
    /// error reports it as `Wide::MAX` or `Wide::MIN`.
    Energy,
}

/// A conservation equation that does not balance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriftError {
    /// The equation that failed.
    pub what: Drifted,
    /// What the ledger says the amount must be.
    pub expected: Wide,
    /// What the state holds.
    pub found: Wide,
}

impl fmt::Display for DriftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.what {
            Drifted::Total(element) => write!(f, "{element:?} total")?,
            Drifted::Reservoir(reservoir, element) => write!(f, "{element:?} in {reservoir:?}")?,
            Drifted::Energy => write!(f, "energy")?,
        }
        write!(
            f,
            " drifted: expected raw {}, found raw {}",
            self.expected.to_raw(),
            self.found.to_raw()
        )
    }
}

impl std::error::Error for DriftError {}

/// The book amount of each element in each reservoir. Amounts are never negative.
///
/// Only `Ledger::transfer` changes them, so nothing here can create or destroy matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservoirs {
    /// Indexed by reservoir, then element.
    amounts: [[Wide; 3]; 7],
}

impl Reservoirs {
    /// A new world's matter. All of it starts in the exogenous reservoir, as C, N, P, and
    /// reaches the rest of the world by `Ledger::transfer`.
    ///
    /// # Panics
    /// If an amount is negative.
    #[must_use]
    pub fn genesis(exogenous: [Wide; 3]) -> Self {
        assert!(
            exogenous.iter().all(|amount| *amount >= Wide::ZERO),
            "reservoirs are never negative"
        );
        let mut amounts = [[Wide::ZERO; 3]; 7];
        amounts[idx(Reservoir::Exogenous.ordinal())] = exogenous;
        Self { amounts }
    }

    /// The amount of `element` in `reservoir`.
    #[must_use]
    pub fn get(&self, reservoir: Reservoir, element: Element) -> Wide {
        self.amounts[idx(reservoir.ordinal())][idx(element.ordinal())]
    }

    /// The amount of `element` over all reservoirs.
    #[must_use]
    pub fn total(&self, element: Element) -> Wide {
        self.amounts
            .iter()
            .fold(Wide::ZERO, |sum, r| sum + r[idx(element.ordinal())])
    }

    /// Appends the canonical encoding (see the module docs).
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&AMOUNTS.to_le_bytes());
        for amount in self.amounts.as_flattened() {
            out.extend_from_slice(&amount.to_raw().to_le_bytes());
        }
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// # Errors
    /// If the length is wrong, the prefix is wrong, or an amount is negative.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (prefix, body) = bytes.split_first_chunk::<4>().ok_or(DecodeError::Length)?;
        if body.len() != idx(AMOUNTS * 8) {
            return Err(DecodeError::Length);
        }
        if u32::from_le_bytes(*prefix) != AMOUNTS {
            return Err(DecodeError::Prefix);
        }
        let mut amounts = [[Wide::ZERO; 3]; 7];
        for (amount, raw) in amounts.as_flattened_mut().iter_mut().zip(wides(body)) {
            *amount = raw;
        }
        if amounts.as_flattened().iter().any(|a| *a < Wide::ZERO) {
            return Err(DecodeError::Negative);
        }
        Ok(Self { amounts })
    }
}

/// The `i64` raws in `bytes`, eight bytes each, as `Wide` values.
fn wides(bytes: &[u8]) -> impl Iterator<Item = Wide> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| Wide::from_raw(i64::from_le_bytes(*c)))
}

/// One recorded movement of matter between reservoirs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flux {
    /// The tick it happened in.
    pub tick: u64,
    /// The element moved.
    pub element: Element,
    /// The reservoir debited.
    pub from: Reservoir,
    /// The reservoir credited.
    pub to: Reservoir,
    /// The amount moved. Never negative.
    pub amount: Wide,
}

/// The audit state of a world: its fixed matter totals, the energy running sums, the
/// energy density of organic carbon and the current tick's fluxes.
///
/// `e_c` is fixed for the ledger's life (design doc section 4.2 fixes it for a world), so
/// `E_0` and every `check` use the same value. A rules change to `chemistry.e_c` takes
/// effect at an epoch start, with a new ledger built by `Ledger::new` from the state at
/// that point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ledger {
    tick: u64,
    /// `X_total` for C, N, P, fixed at world creation.
    totals: [Wide; 3],
    e0: Wide,
    // shortcut: `E_in` and `E_heat` are lifetime sums in one `Wide`, which holds just under
    // 2^47 whole units; the rules cannot bound them, so the world panics once either passes
    // that. Reaching the 1,000,000-tick conservation target needs a ledger to average under
    // 2^47 / 10^6, about 1.4 * 10^8 units a tick, in each sum: about 2,100 units per
    // organism a tick for one full 65,536-organism tile, and 162 times less if one ledger
    // covers every tile. If that proves tight, rebase at each checkpoint or epoch start:
    // fold `E_in - E_heat` into `E_0` and zero both.
    e_in: Wide,
    e_heat: Wide,
    /// Energy per unit of organic carbon, in whole units: the `chemistry.e_c` rule.
    e_c: i64,
    // shortcut: per-tick log only, no history; upgrade when telemetry needs the tape.
    fluxes: Vec<Flux>,
}

impl Ledger {
    /// The ledger of a new world at tick 0. It fixes each element's total at what
    /// `reservoirs` holds and `E_0` at the energy the world starts with, so the world
    /// balances as created. `e_c` is the `chemistry.e_c` rule; the ledger keeps it, and every
    /// later `check` uses it.
    ///
    /// # Panics
    /// If `e_c` is negative or a sum overflows `Wide`.
    #[must_use]
    pub fn new(
        reservoirs: &Reservoirs,
        organisms: &Organisms,
        patch: &MicroPatch,
        e_c: i64,
    ) -> Self {
        assert!(e_c >= 0, "e_c is never negative");
        let (stores, energy) = organism_sums(organisms);
        Self {
            tick: 0,
            totals: Element::ALL.map(|element| reservoirs.total(element)),
            e0: energy_held(stores[0], energy, patch, e_c),
            e_in: Wide::ZERO,
            e_heat: Wide::ZERO,
            e_c,
            fluxes: Vec::new(),
        }
    }

    /// Starts `tick`: later fluxes carry it, and the previous tick's fluxes are dropped.
    pub fn begin_tick(&mut self, tick: u64) {
        self.tick = tick;
        self.fluxes.clear();
    }

    /// The fluxes recorded since `begin_tick`, in the order they happened.
    #[must_use]
    pub fn fluxes(&self) -> &[Flux] {
        &self.fluxes
    }

    /// All energy that has entered the world.
    #[must_use]
    pub fn e_in(&self) -> Wide {
        self.e_in
    }

    /// All energy that has left the world as heat.
    #[must_use]
    pub fn e_heat(&self) -> Wide {
        self.e_heat
    }

    /// Energy per unit of organic carbon, in whole units, fixed when the ledger was made.
    #[must_use]
    pub fn e_c(&self) -> i64 {
        self.e_c
    }

    /// Moves `amount` of `element` from one reservoir to another and records the flux. This
    /// is the only way matter moves between reservoirs.
    ///
    /// It changes the book only. A caller moving matter into or out of the grid or the
    /// organisms changes that state by the same amount, or `check` fails. The caller rounds
    /// the amount toward zero first, so the remainder stays in the source.
    ///
    /// # Errors
    /// If `amount` is negative or more than `from` holds. Nothing changes.
    pub fn transfer(
        &mut self,
        reservoirs: &mut Reservoirs,
        element: Element,
        from: Reservoir,
        to: Reservoir,
        amount: Wide,
    ) -> Result<(), TransferError> {
        if amount < Wide::ZERO {
            return Err(TransferError::Negative);
        }
        if amount > reservoirs.get(from, element) {
            return Err(TransferError::Overdraw);
        }
        let e = idx(element.ordinal());
        reservoirs.amounts[idx(from.ordinal())][e] -= amount;
        reservoirs.amounts[idx(to.ordinal())][e] += amount;
        self.fluxes.push(Flux {
            tick: self.tick,
            element,
            from,
            to,
            amount,
        });
        Ok(())
    }

    /// Records energy entering the world (`E_in`): captured starlight, vent chemistry, or
    /// energy delivered by a perturbation. The caller credits it to whatever received it.
    ///
    /// # Errors
    /// If `amount` is negative.
    ///
    /// # Panics
    /// If `E_in` overflows `Wide`. It is a lifetime sum the rules cannot bound; see the
    /// headroom note on [`Ledger`].
    pub fn capture(&mut self, amount: Wide) -> Result<(), TransferError> {
        if amount < Wide::ZERO {
            return Err(TransferError::Negative);
        }
        self.e_in += amount;
        Ok(())
    }

    /// Records energy leaving the world as heat (`E_heat`): maintenance, movement,
    /// conversion losses, or organic carbon oxidized with nothing capturing its energy.
    ///
    /// # Errors
    /// If `amount` is negative.
    ///
    /// # Panics
    /// If `E_heat` overflows `Wide`. It is a lifetime sum the rules cannot bound; see the
    /// headroom note on [`Ledger`].
    pub fn dissipate(&mut self, amount: Wide) -> Result<(), TransferError> {
        if amount < Wide::ZERO {
            return Err(TransferError::Negative);
        }
        self.e_heat += amount;
        Ok(())
    }

    /// Moves `amount` of `element` from `from` into one pool of the patch cell `(x, y)`,
    /// which then holds `raised`: what [`raised`] worked out before anything moved, so that
    /// a caller can make every check that can panic before its first deposit.
    fn deposit(
        &mut self,
        reservoirs: &mut Reservoirs,
        patch: &mut MicroPatch,
        (pool, element): (Pool, Element),
        from: Reservoir,
        (x, y): (u32, u32),
        (amount, raised): (Fx, Fx),
    ) -> Result<(), TransferError> {
        self.transfer(reservoirs, element, from, Reservoir::Grid, amount.widen())?;
        patch
            .set(pool, element, x, y, raised)
            .expect("the cell is on the patch");
        Ok(())
    }

    /// Nutrient injection or infall: moves `amount` of `element` from the exogenous
    /// reservoir into the inorganic pool of the patch cell `(x, y)`.
    ///
    /// # Errors
    /// If `amount` is negative or more than the exogenous reservoir holds. Nothing changes.
    ///
    /// # Panics
    /// If the cell is outside the patch or its pool overflows `Fx`.
    pub fn inject(
        &mut self,
        reservoirs: &mut Reservoirs,
        patch: &mut MicroPatch,
        element: Element,
        (x, y): (u32, u32),
        amount: Fx,
    ) -> Result<(), TransferError> {
        let to = (Pool::Inorganic, element);
        let new = raised(patch, to, (x, y), amount);
        self.deposit(
            reservoirs,
            patch,
            to,
            Reservoir::Exogenous,
            (x, y),
            (amount, new),
        )
    }

    /// Books a death: all of the organism's C, N and P becomes detritus in its cell, and
    /// its energy store becomes heat. The caller then removes its row with
    /// `Organisms::commit`.
    ///
    /// # Errors
    /// If a store or the energy is negative, or a store is more than the organisms reservoir
    /// holds. Nothing changes.
    ///
    /// # Panics
    /// If the organism is outside the patch, a detritus pool overflows `Fx`, or `E_heat`
    /// overflows `Wide`. All three are checked before anything moves, so a panic leaves
    /// everything unchanged.
    pub fn death(
        &mut self,
        reservoirs: &mut Reservoirs,
        patch: &mut MicroPatch,
        organism: &Organism,
    ) -> Result<(), TransferError> {
        let stores = [organism.c, organism.n, organism.p];
        // Everything that can fail or panic is checked before the first transfer runs, so a
        // rejected death moves nothing and a panicking one leaves the world as it was.
        if organism.energy < Fx::ZERO || stores.iter().any(|s| *s < Fx::ZERO) {
            return Err(TransferError::Negative);
        }
        if Element::ALL
            .into_iter()
            .zip(stores)
            .any(|(e, s)| s.widen() > reservoirs.get(Reservoir::Organisms, e))
        {
            return Err(TransferError::Overdraw);
        }
        let whole = |v: Fx| u32::try_from(v.to_int()).expect("the position is on the patch");
        let cell = (whole(organism.x), whole(organism.y));
        let pools = Element::ALL.map(|element| (Pool::Detritus, element));
        let raised = pools.map(|pool| raised(patch, pool, cell, stores[idx(pool.1.ordinal())]));
        let heat = self
            .e_heat
            .checked_add(organism.energy.widen())
            .expect("E_heat overflow");
        for ((to, store), new) in pools.into_iter().zip(stores).zip(raised) {
            self.deposit(
                reservoirs,
                patch,
                to,
                Reservoir::Organisms,
                cell,
                (store, new),
            )?;
        }
        self.e_heat = heat;
        Ok(())
    }

    /// Checks the matter equation for C, N and P and the energy equation, exactly:
    ///
    /// - the reservoirs of each element sum to its world total;
    /// - the grid and organisms reservoirs equal what `patch` and `organisms` hold;
    /// - `Organisms(energy) + e_c * (biomass C + detritus C) == E_0 + E_in - E_heat`, with the
    ///   ledger's own `e_c`.
    ///
    /// # Errors
    /// The first equation that does not balance, with both sides.
    ///
    /// # Panics
    /// If a sum over the state overflows `Wide`, which validated rules rule out. The energy
    /// running sums cannot make it panic.
    pub fn check(
        &self,
        reservoirs: &Reservoirs,
        organisms: &Organisms,
        patch: &MicroPatch,
    ) -> Result<(), DriftError> {
        let balance = |what, expected: Wide, found: Wide| {
            if expected == found {
                Ok(())
            } else {
                Err(DriftError {
                    what,
                    expected,
                    found,
                })
            }
        };
        let (stores, energy) = organism_sums(organisms);
        for ((element, total), held) in Element::ALL.into_iter().zip(self.totals).zip(stores) {
            balance(Drifted::Total(element), total, reservoirs.total(element))?;
            for (reservoir, found) in [
                (Reservoir::Grid, patch.total(element)),
                (Reservoir::Organisms, held),
            ] {
                let book = reservoirs.get(reservoir, element);
                balance(Drifted::Reservoir(reservoir, element), book, found)?;
            }
        }
        let found = energy_held(stores[0], energy, patch, self.e_c);
        match self.energy_expected() {
            Ok(expected) => balance(Drifted::Energy, expected, found),
            Err(expected) => Err(DriftError {
                what: Drifted::Energy,
                expected,
                found,
            }),
        }
    }

    /// `E_0 + E_in - E_heat`, or, if it is beyond what `Wide` can hold, `Err` with the
    /// bound it passed. Unlike the left side, it is not bounded by the rules: `E_in` and
    /// `E_heat` are lifetime sums that can each be near `Wide::MAX`.
    ///
    /// `E_0` is first combined with the running sum of the opposite sign, which cannot
    /// overflow because `E_in` and `E_heat` are never negative. Only the last step can, and
    /// only if the result itself does not fit.
    fn energy_expected(&self) -> Result<Wide, Wide> {
        if self.e0 < Wide::ZERO {
            (self.e0 + self.e_in)
                .checked_sub(self.e_heat)
                .ok_or(Wide::MIN)
        } else {
            (self.e0 - self.e_heat)
                .checked_add(self.e_in)
                .ok_or(Wide::MAX)
        }
    }

    /// The end-of-tick assertion: debug builds panic if `check` fails. Release builds skip
    /// it.
    pub fn assert_conserved(
        &self,
        reservoirs: &Reservoirs,
        organisms: &Organisms,
        patch: &MicroPatch,
    ) {
        debug_assert_eq!(
            self.check(reservoirs, organisms, patch),
            Ok(()),
            "conservation violated at tick {}",
            self.tick
        );
    }

    /// Appends the canonical encoding (see the module docs).
    ///
    /// # Panics
    /// If the tick holds more than `u32::MAX` fluxes.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.tick.to_le_bytes());
        for amount in self
            .totals
            .iter()
            .chain([&self.e0, &self.e_in, &self.e_heat])
        {
            out.extend_from_slice(&amount.to_raw().to_le_bytes());
        }
        out.extend_from_slice(&self.e_c.to_le_bytes());
        let count = u32::try_from(self.fluxes.len()).expect("flux count fits u32");
        out.extend_from_slice(&count.to_le_bytes());
        for flux in &self.fluxes {
            let tags = [
                flux.element.ordinal(),
                flux.from.ordinal(),
                flux.to.ordinal(),
            ];
            // Every ordinal is below 7, so its low byte is the whole value.
            out.extend(tags.map(|tag| tag.to_le_bytes()[0]));
            out.extend_from_slice(&flux.amount.to_raw().to_le_bytes());
        }
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// # Errors
    /// If the length is wrong, the flux count does not match the bytes that follow, a flux
    /// names an unknown element or reservoir, or an amount or `e_c` is negative.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (tick, rest) = bytes.split_first_chunk::<8>().ok_or(DecodeError::Length)?;
        let (sums, rest) = rest.split_first_chunk::<48>().ok_or(DecodeError::Length)?;
        let (e_c, rest) = rest.split_first_chunk::<8>().ok_or(DecodeError::Length)?;
        let (count, body) = rest.split_first_chunk::<4>().ok_or(DecodeError::Length)?;
        let (records, extra) = body.as_chunks::<11>();
        if !extra.is_empty() {
            return Err(DecodeError::Length);
        }
        // Compared before anything is allocated, so a forged count cannot force a huge Vec.
        if u32::try_from(records.len()) != Ok(u32::from_le_bytes(*count)) {
            return Err(DecodeError::Prefix);
        }
        let tick = u64::from_le_bytes(*tick);
        let e_c = i64::from_le_bytes(*e_c);
        let mut amounts = [Wide::ZERO; 6];
        for (amount, raw) in amounts.iter_mut().zip(wides(sums)) {
            *amount = raw;
        }
        let [c, n, p, e0, e_in, e_heat] = amounts;
        let totals = [c, n, p];
        let fluxes = records
            .iter()
            .map(|&[element, from, to, amount @ ..]| {
                Ok(Flux {
                    tick,
                    element: *tagged(&Element::ALL, element)?,
                    from: *tagged(&Reservoir::ALL, from)?,
                    to: *tagged(&Reservoir::ALL, to)?,
                    amount: Wide::from_raw(i64::from_le_bytes(amount)),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if totals
            .iter()
            .chain([&e0, &e_in, &e_heat])
            .chain(fluxes.iter().map(|flux| &flux.amount))
            .any(|amount| *amount < Wide::ZERO)
            || e_c < 0
        {
            return Err(DecodeError::Negative);
        }
        Ok(Self {
            tick,
            totals,
            e0,
            e_in,
            e_heat,
            e_c,
            fluxes,
        })
    }
}

/// The variant an encoded tag byte names.
fn tagged<T>(all: &[T], tag: u8) -> Result<&T, DecodeError> {
    all.get(idx(u32::from(tag))).ok_or(DecodeError::Tag)
}

/// What one pool of the patch cell `(x, y)` holds after `amount` is added.
///
/// # Panics
/// If the cell is outside the patch or the pool overflows `Fx`.
fn raised(
    patch: &MicroPatch,
    (pool, element): (Pool, Element),
    (x, y): (u32, u32),
    amount: Fx,
) -> Fx {
    patch
        .get(pool, element, x, y)
        .expect("the cell is on the patch")
        + amount
}

/// The C, N and P stores and the energy of every organism, summed.
fn organism_sums(organisms: &Organisms) -> ([Wide; 3], Wide) {
    let mut stores = [Wide::ZERO; 3];
    let mut energy = Wide::ZERO;
    for index in 0..organisms.len() {
        let o = organisms.get(index);
        for (sum, store) in stores.iter_mut().zip([o.c, o.n, o.p]) {
            *sum += store.widen();
        }
        energy += o.energy.widen();
    }
    (stores, energy)
}

/// The left side of the energy equation: the organisms' energy plus `e_c` times the organic
/// carbon, which is the organisms' carbon plus the detritus carbon. Rules validation bounds
/// the whole sum (`Rules::validate_carbon_energy`), so with validated maxima it cannot
/// overflow.
fn energy_held(biomass_c: Wide, energy: Wide, patch: &MicroPatch, e_c: i64) -> Wide {
    energy + (biomass_c + patch.pool_total(Pool::Detritus, Element::Carbon)).mul_int(e_c)
}

#[cfg(test)]
mod tests;
