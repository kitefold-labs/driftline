//! Random worlds for the matter ledgers and the energy budget (design doc section 4.2).
//!
//! Every tick runs random reservoir transfers, nutrient injections, diffusion,
//! decomposition, births and deaths, then checks all three matter ledgers and the energy
//! budget exactly. The checks call `Ledger::check` directly, so they also run in release
//! builds, where the `debug_assert` in `assert_conserved` is compiled out.

use driftline_core::ledger::{Ledger, Reservoir, Reservoirs, TransferError};
use driftline_core::micro::{Element, Pool, SIDE};
use driftline_core::{Fx, MicroPatch, Organism, Organisms, Wide};

#[path = "common/splitmix.rs"]
mod splitmix;
use splitmix::SplitMix64;

/// Energy per unit of organic carbon, as `chemistry.e_c` in a rules file.
const E_C: i64 = 4;
const TICKS: u64 = 30;
/// About a quarter of the organisms die each tick, so 40 births a tick stay far below this.
const CAPACITY: u32 = 1_024;
/// Whole units of each element in the exogenous reservoir at world creation.
const START: i64 = 1_000_000;
/// The reservoirs that have no state behind them yet, so only the book holds them.
const BOOK_ONLY: [Reservoir; 5] = [
    Reservoir::Atmosphere,
    Reservoir::BoundaryLayers,
    Reservoir::Crust,
    Reservoir::MigrationBuffers,
    Reservoir::Exogenous,
];

struct World {
    rng: SplitMix64,
    reservoirs: Reservoirs,
    organisms: Organisms,
    patch: MicroPatch,
    ledger: Ledger,
    next_id: u64,
}

impl World {
    fn new(seed: u64) -> Self {
        let reservoirs = Reservoirs::genesis([Wide::from_int(START); 3]);
        let organisms = Organisms::with_capacity(CAPACITY);
        let patch = MicroPatch::new();
        let ledger = Ledger::new(&reservoirs, &organisms, &patch, E_C);
        Self {
            rng: SplitMix64(seed),
            reservoirs,
            organisms,
            patch,
            ledger,
            next_id: 0,
        }
    }

    /// A value in `0..bound`.
    fn below(&mut self, bound: u32) -> u32 {
        u32::try_from(self.rng.next() % u64::from(bound)).expect("below a u32 bound")
    }

    /// A non-negative raw amount below `bound`.
    fn amount(&mut self, bound: u32) -> Fx {
        Fx::from_raw(i32::try_from(self.below(bound)).expect("bound is below 2^31"))
    }

    fn element(&mut self) -> Element {
        Element::ALL[driftline_core::index::idx(self.below(3))]
    }

    fn book_only(&mut self) -> Reservoir {
        BOOK_ONLY[driftline_core::index::idx(self.below(5))]
    }

    /// Transfers between the book-only reservoirs. Amounts run from about -2048 to 2048
    /// units, so some are negative and some overdraw: those must be rejected, not clamped.
    fn random_transfers(&mut self) {
        for _ in 0..8 {
            let (element, from, to) = (self.element(), self.book_only(), self.book_only());
            let amount = Wide::from_raw(i64::from(self.rng.next_i32() >> 4));
            let want = if amount < Wide::ZERO {
                Err(TransferError::Negative)
            } else if amount > self.reservoirs.get(from, element) {
                Err(TransferError::Overdraw)
            } else {
                Ok(())
            };
            let got = self
                .ledger
                .transfer(&mut self.reservoirs, element, from, to, amount);
            assert_eq!(got, want);
        }
    }

    /// Nutrient injection: up to 8 units into random cells, drawn from the exogenous reservoir.
    fn injections(&mut self) {
        for _ in 0..200 {
            let (element, cell) = (self.element(), (self.below(SIDE), self.below(SIDE)));
            let amount = self.amount(8 << 16);
            self.ledger
                .inject(&mut self.reservoirs, &mut self.patch, element, cell, amount)
                .expect("the exogenous reservoir holds far more than is injected");
        }
    }

    /// Diffusion and decomposition stay inside the grid. Decomposed detritus carbon is
    /// oxidized with nothing capturing its energy, so that energy is heat.
    fn chemistry(&mut self) {
        self.patch.diffuse(Fx::from_raw(8_000));
        let before = self.patch.pool_total(Pool::Detritus, Element::Carbon);
        self.patch.decompose(Fx::from_raw(3_277));
        let oxidized = before - self.patch.pool_total(Pool::Detritus, Element::Carbon);
        self.ledger
            .dissipate(oxidized.mul_int(E_C))
            .expect("decomposition only lowers detritus");
    }

    /// Newborns, each built from a random fraction of its cell's inorganic pools. The
    /// fraction is rounded toward zero and the remainder stays in the cell.
    fn births(&mut self, tick: u64) -> Vec<Organism> {
        let mut births = Vec::new();
        for _ in 0..40 {
            let (x, y) = (self.below(SIDE), self.below(SIDE));
            let mut stores = [Fx::ZERO; 3];
            for (store, element) in stores.iter_mut().zip(Element::ALL) {
                let held = self
                    .patch
                    .get(Pool::Inorganic, element, x, y)
                    .expect("on the patch");
                *store = held * self.amount(1 << 16);
                self.patch
                    .set(Pool::Inorganic, element, x, y, held - *store)
                    .expect("on the patch");
                self.ledger
                    .transfer(
                        &mut self.reservoirs,
                        element,
                        Reservoir::Grid,
                        Reservoir::Organisms,
                        store.widen(),
                    )
                    .expect("the grid reservoir holds what its cells hold");
            }
            let energy = self.amount(16 << 16);
            // Starlight pays for the newborn's energy store and for fixing its carbon.
            self.ledger
                .capture(energy.widen() + stores[0].widen().mul_int(E_C))
                .expect("not negative");
            self.next_id += 1;
            births.push(Organism {
                id: self.next_id,
                birth_tick: tick,
                x: Fx::from_int(i32::try_from(x).expect("below 128")),
                y: Fx::from_int(i32::try_from(y).expect("below 128")),
                energy,
                c: stores[0],
                n: stores[1],
                p: stores[2],
                ..Organism::default()
            });
        }
        births
    }

    /// About a quarter of the organisms die: their matter becomes detritus, their energy heat.
    fn deaths(&mut self) -> Vec<u32> {
        let mut dead = Vec::new();
        for index in 0..self.organisms.len() {
            if self.rng.next().is_multiple_of(4) {
                self.ledger
                    .death(
                        &mut self.reservoirs,
                        &mut self.patch,
                        &self.organisms.get(index),
                    )
                    .expect("a booked organism");
                dead.push(index);
            }
        }
        dead
    }

    /// The end-of-tick assertion: zero drift in C, N and P and an exactly balanced energy budget.
    fn assert_zero_drift(&self, tick: u64) {
        assert_eq!(
            self.ledger
                .check(&self.reservoirs, &self.organisms, &self.patch, E_C),
            Ok(()),
            "tick {tick}"
        );
        self.ledger
            .assert_conserved(&self.reservoirs, &self.organisms, &self.patch, E_C);
        for element in Element::ALL {
            assert_eq!(self.reservoirs.total(element), Wide::from_int(START));
        }
        assert!(self.ledger.fluxes().iter().all(|flux| flux.tick == tick));
    }

    /// The canonical bytes of the ledger, the reservoirs and the patch.
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.ledger.encode(&mut bytes);
        assert_eq!(Ledger::decode(&bytes).as_ref(), Ok(&self.ledger));
        let ledger_len = bytes.len();
        self.reservoirs.encode(&mut bytes);
        assert_eq!(
            Reservoirs::decode(&bytes[ledger_len..]).as_ref(),
            Ok(&self.reservoirs)
        );
        self.patch.encode(&mut bytes);
        bytes
    }
}

/// Runs one random world, checking conservation every tick, and returns its final bytes.
fn run(seed: u64) -> Vec<u8> {
    let mut world = World::new(seed);
    for tick in 1..=TICKS {
        world.ledger.begin_tick(tick);
        world.random_transfers();
        world.injections();
        world.chemistry();
        let births = world.births(tick);
        let dead = world.deaths();
        world.organisms.commit(&dead, &births);
        world.assert_zero_drift(tick);
    }
    // The run exercised every kind of event, so the checks above were not vacuous.
    assert!(!world.organisms.is_empty());
    assert!(world.ledger.e_in() > Wide::ZERO);
    assert!(world.ledger.e_heat() > Wide::ZERO);
    assert!(world.patch.pool_total(Pool::Detritus, Element::Carbon) > Wide::ZERO);
    for reservoir in Reservoir::ALL {
        let held = Element::ALL.map(|element| world.reservoirs.get(reservoir, element));
        assert!(
            held.iter().any(|amount| *amount > Wide::ZERO),
            "{reservoir:?}"
        );
    }
    world.encode()
}

#[test]
fn random_worlds_finish_with_zero_drift() {
    for seed in 1..=6 {
        run(seed);
    }
}

#[test]
fn the_same_seed_replays_to_the_same_bytes() {
    assert_eq!(run(7), run(7));
    assert_ne!(run(7), run(8));
}
