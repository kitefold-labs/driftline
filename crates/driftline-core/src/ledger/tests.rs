use super::*;
use crate::micro::SIDE;

const C: Element = Element::Carbon;
const N: Element = Element::Nitrogen;
const P: Element = Element::Phosphorus;
const E_C: i64 = 4;

fn w(n: i64) -> Wide {
    Wide::from_int(n)
}

struct World {
    reservoirs: Reservoirs,
    organisms: Organisms,
    patch: MicroPatch,
    ledger: Ledger,
}

impl World {
    /// An empty world with 1000 C, 500 N and 100 P in the exogenous reservoir.
    fn new() -> Self {
        let reservoirs = Reservoirs::genesis([w(1000), w(500), w(100)]);
        let organisms = Organisms::with_capacity(8);
        let patch = MicroPatch::new();
        let ledger = Ledger::new(&reservoirs, &organisms, &patch, E_C);
        Self {
            reservoirs,
            organisms,
            patch,
            ledger,
        }
    }

    fn check(&self) -> Result<(), DriftError> {
        self.ledger
            .check(&self.reservoirs, &self.organisms, &self.patch)
    }

    fn transfer(
        &mut self,
        element: Element,
        from: Reservoir,
        to: Reservoir,
        amount: Wide,
    ) -> Result<(), TransferError> {
        self.ledger
            .transfer(&mut self.reservoirs, element, from, to, amount)
    }

    /// Adds an organism built from exogenous matter and captured energy, fully booked.
    fn spawn(&mut self, o: Organism) {
        for (element, store) in Element::ALL.into_iter().zip([o.c, o.n, o.p]) {
            self.transfer(
                element,
                Reservoir::Exogenous,
                Reservoir::Organisms,
                store.widen(),
            )
            .unwrap();
        }
        // The energy store, plus the cost of fixing the carbon.
        self.ledger
            .capture(o.energy.widen() + o.c.widen().mul_int(E_C))
            .unwrap();
        self.organisms.commit(&[], &[o]);
    }

    fn detritus(&self, element: Element, x: u32, y: u32) -> Fx {
        self.patch.get(Pool::Detritus, element, x, y).unwrap()
    }
}

/// An organism in cell (3, 5) holding 10 energy, 6 C, 4 N and 2 P.
fn organism() -> Organism {
    Organism {
        id: 1,
        x: Fx::from_int(3),
        y: Fx::from_int(5),
        energy: Fx::from_int(10),
        c: Fx::from_int(6),
        n: Fx::from_int(4),
        p: Fx::from_int(2),
        ..Organism::default()
    }
}

#[test]
fn genesis_puts_all_matter_in_the_exogenous_reservoir() {
    let world = World::new();
    assert_eq!(world.reservoirs.get(Reservoir::Exogenous, C), w(1000));
    assert_eq!(world.reservoirs.get(Reservoir::Exogenous, P), w(100));
    for reservoir in &Reservoir::ALL[..6] {
        assert_eq!(world.reservoirs.get(*reservoir, C), Wide::ZERO);
    }
    assert_eq!(world.reservoirs.total(N), w(500));
    assert_eq!(world.check(), Ok(()));
}

#[test]
#[should_panic(expected = "reservoirs are never negative")]
fn genesis_rejects_a_negative_amount() {
    let _ = Reservoirs::genesis([w(1), w(-1), w(1)]);
}

#[test]
fn transfer_debits_and_credits_the_same_amount_and_records_the_flux() {
    let mut world = World::new();
    world.ledger.begin_tick(9);
    let amount = Wide::from_raw(12_345);
    world
        .transfer(N, Reservoir::Exogenous, Reservoir::Crust, amount)
        .unwrap();
    assert_eq!(
        world.reservoirs.get(Reservoir::Exogenous, N),
        w(500) - amount
    );
    assert_eq!(world.reservoirs.get(Reservoir::Crust, N), amount);
    // Nothing else moved, and the total is unchanged.
    assert_eq!(world.reservoirs.get(Reservoir::Crust, C), Wide::ZERO);
    assert_eq!(world.reservoirs.total(N), w(500));
    assert_eq!(
        world.ledger.fluxes(),
        [Flux {
            tick: 9,
            element: N,
            from: Reservoir::Exogenous,
            to: Reservoir::Crust,
            amount
        }]
    );
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn transfer_rejects_a_negative_amount_and_an_overdraw_and_changes_nothing() {
    let mut world = World::new();
    let before = world.reservoirs.clone();
    assert_eq!(
        world.transfer(
            C,
            Reservoir::Exogenous,
            Reservoir::Crust,
            Wide::from_raw(-1)
        ),
        Err(TransferError::Negative)
    );
    assert_eq!(
        world.transfer(
            C,
            Reservoir::Exogenous,
            Reservoir::Crust,
            w(1000) + Wide::from_raw(1)
        ),
        Err(TransferError::Overdraw)
    );
    assert_eq!(
        world.transfer(
            C,
            Reservoir::Crust,
            Reservoir::Atmosphere,
            Wide::from_raw(1)
        ),
        Err(TransferError::Overdraw)
    );
    assert_eq!(world.reservoirs, before);
    assert_eq!(world.ledger.fluxes(), []);
}

#[test]
fn transfer_can_empty_a_reservoir_and_a_zero_transfer_moves_nothing() {
    let mut world = World::new();
    world
        .transfer(P, Reservoir::Exogenous, Reservoir::Atmosphere, w(100))
        .unwrap();
    assert_eq!(world.reservoirs.get(Reservoir::Exogenous, P), Wide::ZERO);
    world
        .transfer(P, Reservoir::Exogenous, Reservoir::Atmosphere, Wide::ZERO)
        .unwrap();
    assert_eq!(world.reservoirs.get(Reservoir::Atmosphere, P), w(100));
    assert_eq!(world.ledger.fluxes().len(), 2);
    assert_eq!(world.ledger.fluxes()[1].amount, Wide::ZERO);
}

#[test]
fn an_amount_rounded_toward_zero_leaves_the_remainder_in_the_source() {
    let mut world = World::new();
    world
        .transfer(C, Reservoir::Exogenous, Reservoir::Atmosphere, w(1000))
        .unwrap();
    // A third of 1000 units is not a whole number of raw units: 65_536_000 / 3 truncates.
    let third = Wide::from_raw(w(1000).to_raw() / 3);
    for _ in 0..3 {
        world
            .transfer(C, Reservoir::Atmosphere, Reservoir::Crust, third)
            .unwrap();
    }
    assert_eq!(
        world.reservoirs.get(Reservoir::Atmosphere, C),
        Wide::from_raw(1)
    );
    assert_eq!(
        world.reservoirs.get(Reservoir::Crust, C),
        w(1000) - Wide::from_raw(1)
    );
    assert_eq!(world.reservoirs.total(C), w(1000));
}

#[test]
fn begin_tick_stamps_later_fluxes_and_drops_earlier_ones() {
    let mut world = World::new();
    world
        .transfer(C, Reservoir::Exogenous, Reservoir::Crust, w(1))
        .unwrap();
    assert_eq!(world.ledger.fluxes()[0].tick, 0);
    world.ledger.begin_tick(3);
    assert_eq!(world.ledger.fluxes(), []);
    world
        .transfer(C, Reservoir::Exogenous, Reservoir::Crust, w(1))
        .unwrap();
    assert_eq!(world.ledger.fluxes()[0].tick, 3);
    // The matter moved in the dropped tick is still where it went.
    assert_eq!(world.reservoirs.get(Reservoir::Crust, C), w(2));
}

#[test]
fn inject_moves_exogenous_matter_into_the_inorganic_pool_of_one_cell() {
    let mut world = World::new();
    let amount = Fx::from_raw(77_777);
    for _ in 0..2 {
        world
            .ledger
            .inject(&mut world.reservoirs, &mut world.patch, P, (7, 9), amount)
            .unwrap();
    }
    assert_eq!(
        world.patch.get(Pool::Inorganic, P, 7, 9),
        Some(amount + amount)
    );
    assert_eq!(
        world.reservoirs.get(Reservoir::Grid, P),
        (amount + amount).widen()
    );
    assert_eq!(
        world.reservoirs.get(Reservoir::Exogenous, P),
        w(100) - (amount + amount).widen()
    );
    assert_eq!(world.ledger.fluxes()[0].from, Reservoir::Exogenous);
    assert_eq!(world.ledger.fluxes()[0].to, Reservoir::Grid);
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn inject_rejects_an_overdraw_and_a_negative_amount_and_leaves_the_patch_alone() {
    let mut world = World::new();
    let inject = |world: &mut World, amount| {
        world
            .ledger
            .inject(&mut world.reservoirs, &mut world.patch, P, (0, 0), amount)
    };
    assert_eq!(
        inject(&mut world, Fx::from_int(101)),
        Err(TransferError::Overdraw)
    );
    assert_eq!(
        inject(&mut world, Fx::from_raw(-1)),
        Err(TransferError::Negative)
    );
    assert_eq!(world.patch, MicroPatch::new());
    assert_eq!(world.check(), Ok(()));
}

#[test]
#[should_panic(expected = "the cell is on the patch")]
fn inject_outside_the_patch_panics() {
    let mut world = World::new();
    let _ = world.ledger.inject(
        &mut world.reservoirs,
        &mut world.patch,
        C,
        (SIDE, 0),
        Fx::ONE,
    );
}

#[test]
fn death_moves_every_store_to_detritus_in_the_cell_and_the_energy_to_heat() {
    let mut world = World::new();
    world.spawn(organism());
    world.spawn(Organism {
        id: 2,
        ..organism()
    });
    assert_eq!(world.check(), Ok(()));
    let heat_before = world.ledger.e_heat();

    let dying = world.organisms.get(0);
    world
        .ledger
        .death(&mut world.reservoirs, &mut world.patch, &dying)
        .unwrap();
    world.organisms.commit(&[0], &[]);

    // The organisms term dropped by exactly what the cell's detritus gained.
    for (element, store) in [(C, 6), (N, 4), (P, 2)] {
        assert_eq!(world.detritus(element, 3, 5).widen(), w(store));
        assert_eq!(
            world.reservoirs.get(Reservoir::Organisms, element),
            w(store)
        );
        assert_eq!(world.reservoirs.get(Reservoir::Grid, element), w(store));
        assert_eq!(world.patch.total(element), w(store));
    }
    assert_eq!(world.ledger.e_heat() - heat_before, w(10));
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn death_rejects_negative_stores_and_an_unbooked_organism_and_changes_nothing() {
    let mut world = World::new();
    world.spawn(organism());
    let before = (world.reservoirs.clone(), world.ledger.clone());
    let mut death = |o: Organism| {
        world
            .ledger
            .death(&mut world.reservoirs, &mut world.patch, &o)
    };
    let negative_store = Organism {
        p: Fx::from_raw(-1),
        ..organism()
    };
    let negative_energy = Organism {
        energy: Fx::from_raw(-1),
        ..organism()
    };
    // Holds more phosphorus than the organisms reservoir does: C and N alone would pass.
    let unbooked = Organism {
        p: Fx::from_int(3),
        ..organism()
    };
    assert_eq!(death(negative_store), Err(TransferError::Negative));
    assert_eq!(death(negative_energy), Err(TransferError::Negative));
    assert_eq!(death(unbooked), Err(TransferError::Overdraw));
    assert_eq!((world.reservoirs.clone(), world.ledger.clone()), before);
    assert_eq!(world.patch, MicroPatch::new());
}

/// Runs `f`, which must panic, and returns its panic message.
fn panic_message(f: impl FnOnce()) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_err();
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|m| (*m).to_owned()))
        .unwrap()
}

#[test]
fn a_death_that_would_overflow_detritus_panics_before_anything_moves() {
    let mut world = World::new();
    world.spawn(organism());
    // Only the nitrogen pool is full: carbon, which comes first, would fit.
    world.patch.set(Pool::Detritus, N, 3, 5, Fx::MAX).unwrap();
    let before = (
        world.reservoirs.clone(),
        world.ledger.clone(),
        world.patch.clone(),
    );
    let dying = world.organisms.get(0);
    let message = panic_message(|| {
        let _ = world
            .ledger
            .death(&mut world.reservoirs, &mut world.patch, &dying);
    });
    assert!(message.contains("overflow"), "{message}");
    assert_eq!(
        (world.reservoirs, world.ledger, world.patch),
        before,
        "nothing moved"
    );
}

#[test]
fn a_death_that_would_overflow_e_heat_panics_before_anything_moves() {
    let mut world = World::new();
    world.spawn(organism());
    world.ledger.dissipate(Wide::MAX).unwrap();
    let before = (
        world.reservoirs.clone(),
        world.ledger.clone(),
        world.patch.clone(),
    );
    let dying = world.organisms.get(0);
    let message = panic_message(|| {
        let _ = world
            .ledger
            .death(&mut world.reservoirs, &mut world.patch, &dying);
    });
    assert!(message.contains("E_heat overflow"), "{message}");
    assert_eq!(
        (world.reservoirs, world.ledger, world.patch),
        before,
        "nothing moved"
    );
}

#[test]
#[should_panic(expected = "overflow")]
fn e_in_past_wide_panics() {
    let mut world = World::new();
    world.ledger.capture(Wide::MAX).unwrap();
    let _ = world.ledger.capture(Wide::from_raw(1));
}

#[test]
fn check_does_not_overflow_on_large_energy_sums() {
    // A world that starts holding energy, so E_0 > 0, then captures and loses Wide::MAX:
    // E_0 + E_in alone would not fit.
    let mut world = World::new();
    world.spawn(organism());
    world.ledger = Ledger::new(&world.reservoirs, &world.organisms, &world.patch, E_C);
    world.ledger.capture(Wide::MAX).unwrap();
    world.ledger.dissipate(Wide::MAX).unwrap();
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn an_energy_side_beyond_wide_is_reported_as_drift() {
    let mut world = World::new();
    world.spawn(organism());
    world.ledger = Ledger::new(&world.reservoirs, &world.organisms, &world.patch, E_C);
    let held = w(10 + 6 * E_C);
    world.ledger.capture(Wide::MAX).unwrap();
    assert_eq!(
        world.check(),
        Err(DriftError {
            what: Drifted::Energy,
            expected: Wide::MAX,
            found: held
        })
    );

    // A world that starts with negative energy, so E_0 < 0, then loses Wide::MAX.
    // It holds no matter, so nothing needs booking.
    let mut world = World::new();
    world.organisms.commit(
        &[],
        &[Organism {
            energy: Fx::from_int(-10),
            ..Organism::default()
        }],
    );
    world.ledger = Ledger::new(&world.reservoirs, &world.organisms, &world.patch, E_C);
    assert_eq!(world.check(), Ok(()));
    world.ledger.dissipate(Wide::MAX).unwrap();
    assert_eq!(
        world.check(),
        Err(DriftError {
            what: Drifted::Energy,
            expected: Wide::MIN,
            found: w(-10)
        })
    );
    // Enough E_in brings it back into range: E_0 + E_in - E_heat = -10 + 20 - MAX.
    world.ledger.capture(w(20)).unwrap();
    assert_eq!(world.check().unwrap_err().expected, w(10) - Wide::MAX);
}

#[test]
fn the_ledger_keeps_e_c() {
    let world = World::new();
    assert_eq!(world.ledger.e_c(), E_C);
}

#[test]
#[should_panic(expected = "e_c is never negative")]
fn a_negative_e_c_is_rejected() {
    let _ = Ledger::new(
        &Reservoirs::genesis([w(1), w(1), w(1)]),
        &Organisms::with_capacity(0),
        &MicroPatch::new(),
        -1,
    );
}

#[test]
fn captured_energy_balances_only_once_something_holds_it() {
    let mut world = World::new();
    world.ledger.capture(w(5)).unwrap();
    assert_eq!(world.ledger.e_in(), w(5));
    assert_eq!(
        world.check(),
        Err(DriftError {
            what: Drifted::Energy,
            expected: w(5),
            found: Wide::ZERO
        })
    );
    // Lost again as heat: the budget balances with nothing held.
    world.ledger.dissipate(w(5)).unwrap();
    assert_eq!(world.ledger.e_heat(), w(5));
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn energy_entries_reject_negative_amounts() {
    let mut world = World::new();
    assert_eq!(
        world.ledger.capture(Wide::from_raw(-1)),
        Err(TransferError::Negative)
    );
    assert_eq!(
        world.ledger.dissipate(Wide::from_raw(-1)),
        Err(TransferError::Negative)
    );
    assert_eq!(world.ledger.e_in(), Wide::ZERO);
    assert_eq!(world.ledger.e_heat(), Wide::ZERO);
}

#[test]
fn oxidizing_carbon_into_an_organisms_energy_store_needs_no_energy_entry() {
    let mut world = World::new();
    world.spawn(organism());
    let (e_in, e_heat) = (world.ledger.e_in(), world.ledger.e_heat());
    // Respiration: 2 C leaves the organism as inorganic carbon and becomes 2 * e_c energy.
    let respired = Organism {
        c: Fx::from_int(4),
        energy: Fx::from_int(10 + 2 * 4),
        ..organism()
    };
    world.organisms.commit(&[0], &[respired]);
    world
        .transfer(C, Reservoir::Organisms, Reservoir::Grid, w(2))
        .unwrap();
    world
        .patch
        .set(Pool::Inorganic, C, 3, 5, Fx::from_int(2))
        .unwrap();
    assert_eq!(world.check(), Ok(()));
    assert_eq!((world.ledger.e_in(), world.ledger.e_heat()), (e_in, e_heat));
}

#[test]
fn decomposed_detritus_carbon_must_be_booked_as_heat() {
    let mut world = World::new();
    world.spawn(organism());
    let dying = world.organisms.get(0);
    world
        .ledger
        .death(&mut world.reservoirs, &mut world.patch, &dying)
        .unwrap();
    world.organisms.commit(&[0], &[]);
    assert_eq!(world.check(), Ok(()));

    // Half of the 6 detritus C becomes inorganic. Matter still balances; energy does not.
    world.patch.decompose(Fx::from_raw(Fx::ONE.to_raw() / 2));
    let energy = world.check().unwrap_err();
    assert_eq!(energy.what, Drifted::Energy);
    assert_eq!(energy.expected - energy.found, w(3 * E_C));
    world.ledger.dissipate(w(3 * E_C)).unwrap();
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn new_counts_the_energy_a_world_starts_with() {
    // A world created with detritus carbon already in the grid: 5 C holds 5 * e_c energy.
    let mut world = World::new();
    world
        .transfer(C, Reservoir::Exogenous, Reservoir::Grid, w(5))
        .unwrap();
    world
        .patch
        .set(Pool::Detritus, C, 0, 0, Fx::from_int(5))
        .unwrap();
    assert_eq!(world.check().unwrap_err().what, Drifted::Energy);
    world.ledger = Ledger::new(&world.reservoirs, &world.organisms, &world.patch, E_C);
    assert_eq!(world.check(), Ok(()));
}

#[test]
fn check_names_the_element_and_reservoir_that_drifted() {
    // Matter put in the patch without a transfer.
    let mut world = World::new();
    world
        .patch
        .set(Pool::Inorganic, N, 1, 1, Fx::from_raw(3))
        .unwrap();
    assert_eq!(
        world.check(),
        Err(DriftError {
            what: Drifted::Reservoir(Reservoir::Grid, N),
            expected: Wide::ZERO,
            found: Wide::from_raw(3)
        })
    );

    // An organism added without a transfer: carbon is the first element found.
    let mut world = World::new();
    world.organisms.commit(&[], &[organism()]);
    assert_eq!(
        world.check(),
        Err(DriftError {
            what: Drifted::Reservoir(Reservoir::Organisms, C),
            expected: Wide::ZERO,
            found: w(6)
        })
    );

    // A transfer booked without changing the organisms.
    let mut world = World::new();
    world
        .transfer(P, Reservoir::Exogenous, Reservoir::Organisms, w(1))
        .unwrap();
    assert_eq!(
        world.check().unwrap_err().what,
        Drifted::Reservoir(Reservoir::Organisms, P)
    );
}

#[test]
fn check_catches_a_tampered_reservoir() {
    let mut world = World::new();
    let mut bytes = Vec::new();
    world.reservoirs.encode(&mut bytes);
    // The atmosphere's phosphorus is the third amount; one raw unit appears from nowhere.
    bytes[4 + 2 * 8] = 1;
    world.reservoirs = Reservoirs::decode(&bytes).unwrap();
    assert_eq!(
        world.check(),
        Err(DriftError {
            what: Drifted::Total(P),
            expected: w(100),
            found: w(100) + Wide::from_raw(1)
        })
    );
}

#[test]
fn assert_conserved_passes_on_a_balanced_world() {
    let mut world = World::new();
    world.spawn(organism());
    // `assert_conserved` compiles out in release builds; `check` keeps the test meaningful.
    assert_eq!(world.check(), Ok(()));
    world
        .ledger
        .assert_conserved(&world.reservoirs, &world.organisms, &world.patch);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "conservation violated at tick 4")]
fn assert_conserved_panics_on_drift_in_debug_builds() {
    let mut world = World::new();
    world.ledger.begin_tick(4);
    world
        .patch
        .set(Pool::Detritus, C, 0, 0, Fx::from_raw(1))
        .unwrap();
    world
        .ledger
        .assert_conserved(&world.reservoirs, &world.organisms, &world.patch);
}

/// A ledger at tick 7 holding one flux and both energy sums.
fn small() -> (Reservoirs, Ledger) {
    let mut reservoirs = Reservoirs::genesis([w(3), w(2), w(1)]);
    let mut ledger = Ledger::new(
        &reservoirs,
        &Organisms::with_capacity(0),
        &MicroPatch::new(),
        E_C,
    );
    ledger.begin_tick(7);
    ledger
        .transfer(
            &mut reservoirs,
            N,
            Reservoir::Exogenous,
            Reservoir::Atmosphere,
            Wide::from_raw(5),
        )
        .unwrap();
    ledger.capture(Wide::from_raw(9)).unwrap();
    ledger.dissipate(Wide::from_raw(4)).unwrap();
    (reservoirs, ledger)
}

fn encoded(ledger: &Ledger) -> Vec<u8> {
    let mut bytes = Vec::new();
    ledger.encode(&mut bytes);
    bytes
}

#[test]
fn ledger_encoding_is_byte_exact() {
    #[rustfmt::skip]
    let golden: [u8; 79] = [
        7, 0, 0, 0, 0, 0, 0, 0, // tick
        0, 0, 3, 0, 0, 0, 0, 0, // C total: 3 whole units
        0, 0, 2, 0, 0, 0, 0, 0, // N total
        0, 0, 1, 0, 0, 0, 0, 0, // P total
        0, 0, 0, 0, 0, 0, 0, 0, // E_0
        9, 0, 0, 0, 0, 0, 0, 0, // E_in
        4, 0, 0, 0, 0, 0, 0, 0, // E_heat
        4, 0, 0, 0, 0, 0, 0, 0, // e_c: 4 whole units, not a raw
        1, 0, 0, 0, // flux count
        1, 6, 0, // nitrogen, from exogenous, to atmosphere
        5, 0, 0, 0, 0, 0, 0, 0, // amount
    ];
    let (_, ledger) = small();
    assert_eq!(encoded(&ledger), golden);
    assert_eq!(Ledger::decode(&golden), Ok(ledger));
}

#[test]
fn reservoirs_encoding_is_byte_exact_and_round_trips() {
    let (reservoirs, _) = small();
    let mut bytes = Vec::new();
    reservoirs.encode(&mut bytes);
    assert_eq!(bytes.len(), 4 + 21 * 8);
    assert_eq!(bytes[..4], 21u32.to_le_bytes());
    // Atmosphere N is the second amount; exogenous N is the second of the last three.
    assert_eq!(bytes[4 + 8..4 + 16], 5i64.to_le_bytes());
    assert_eq!(
        bytes[4 + 19 * 8..4 + 20 * 8],
        ((2i64 << 16) - 5).to_le_bytes()
    );
    assert_eq!(Reservoirs::decode(&bytes), Ok(reservoirs));
}

#[test]
fn ledger_encoding_round_trips_with_and_without_fluxes() {
    let (_, mut ledger) = small();
    assert_eq!(Ledger::decode(&encoded(&ledger)), Ok(ledger.clone()));
    ledger.begin_tick(8);
    let bytes = encoded(&ledger);
    assert_eq!(bytes.len(), 68);
    assert_eq!(Ledger::decode(&bytes), Ok(ledger));
}

#[test]
fn ledger_decode_rejects_truncated_and_over_long_input() {
    let bytes = encoded(&small().1);
    for cut in [0, 55, 56, 63, 64, 67, bytes.len() - 1] {
        assert_eq!(
            Ledger::decode(&bytes[..cut]),
            Err(DecodeError::Length),
            "{cut}"
        );
    }
    let mut long = bytes.clone();
    long.push(0);
    assert_eq!(Ledger::decode(&long), Err(DecodeError::Length));
    // A whole flux fewer or more than the count says.
    assert_eq!(Ledger::decode(&bytes[..68]), Err(DecodeError::Prefix));
    long.extend_from_slice(&[0; 10]);
    assert_eq!(Ledger::decode(&long), Err(DecodeError::Prefix));
}

#[test]
fn ledger_decode_rejects_a_forged_huge_count_without_allocating() {
    let mut bytes = encoded(&small().1);
    bytes[64..68].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(Ledger::decode(&bytes), Err(DecodeError::Prefix));
}

#[test]
fn ledger_decode_rejects_unknown_tags_and_negative_amounts() {
    let bytes = encoded(&small().1);
    // The element, source and destination bytes of the flux.
    for (at, tag) in [(68, 3), (69, 7), (70, 255)] {
        let mut bad = bytes.clone();
        bad[at] = tag;
        assert_eq!(Ledger::decode(&bad), Err(DecodeError::Tag), "{at}");
    }
    // The top byte of each total, of each energy sum, of e_c and of the flux amount.
    for at in [15, 23, 31, 39, 47, 55, 63, 78] {
        let mut bad = bytes.clone();
        bad[at] = 0x80;
        assert_eq!(Ledger::decode(&bad), Err(DecodeError::Negative), "{at}");
    }
}

#[test]
fn reservoirs_decode_rejects_bad_length_prefix_and_negative_amounts() {
    let mut bytes = Vec::new();
    small().0.encode(&mut bytes);
    assert_eq!(Reservoirs::decode(&bytes[..3]), Err(DecodeError::Length));
    assert_eq!(
        Reservoirs::decode(&bytes[..bytes.len() - 1]),
        Err(DecodeError::Length)
    );
    let mut long = bytes.clone();
    long.push(0);
    assert_eq!(Reservoirs::decode(&long), Err(DecodeError::Length));
    let mut prefix = bytes.clone();
    prefix[0] = 20;
    assert_eq!(Reservoirs::decode(&prefix), Err(DecodeError::Prefix));
    let mut negative = bytes;
    negative[4 + 7] = 0x80;
    assert_eq!(Reservoirs::decode(&negative), Err(DecodeError::Negative));
}

#[test]
fn errors_display() {
    assert!(TransferError::Negative.to_string().contains("negative"));
    assert!(TransferError::Overdraw.to_string().contains("holds less"));
    assert!(DecodeError::Length.to_string().contains("length"));
    assert!(DecodeError::Prefix.to_string().contains("prefix"));
    assert!(DecodeError::Tag.to_string().contains("unknown"));
    assert!(DecodeError::Negative.to_string().contains("negative"));
    let drift = |what| DriftError {
        what,
        expected: Wide::from_raw(2),
        found: Wide::from_raw(3),
    };
    assert_eq!(
        drift(Drifted::Total(C)).to_string(),
        "Carbon total drifted: expected raw 2, found raw 3"
    );
    assert_eq!(
        drift(Drifted::Reservoir(Reservoir::Grid, P)).to_string(),
        "Phosphorus in Grid drifted: expected raw 2, found raw 3"
    );
    assert_eq!(
        drift(Drifted::Energy).to_string(),
        "energy drifted: expected raw 2, found raw 3"
    );
}
