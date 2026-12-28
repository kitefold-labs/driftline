//! `Perturbation`: encoding, application and ordering inside `World::step_with`.

use driftline_core::canon::Reader;
use driftline_core::index::idx;
use driftline_core::micro::{Element, Pool};
use driftline_core::observe::{AppliedPerturbation, Observer};
use driftline_core::rules::Rules;
use driftline_core::{Fx, Perturbation, PerturbationError, PerturbationKind, World};

const RULES: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n\
     [speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n";

fn world() -> World {
    let rules: Rules = RULES.parse().expect("valid rules");
    World::new(5, &rules, 2, 20).expect("founders fit")
}

fn p(seq: u64, apply_tick: u64, tile: u16, amount: i32) -> Perturbation {
    Perturbation {
        seq,
        apply_tick,
        kind: PerturbationKind::AddInorganic,
        tile,
        x: 3,
        y: 4,
        element: Element::Nitrogen,
        amount: Fx::from_raw(amount),
    }
}

fn pool(world: &World, tile: u32, element: Element) -> Fx {
    world.state().tiles[idx(tile)]
        .patch
        .get(Pool::Inorganic, element, 3, 4)
        .expect("on the patch")
}

#[derive(Default)]
struct Seen(Vec<AppliedPerturbation>);

impl Observer for Seen {
    fn perturbation(&mut self, applied: AppliedPerturbation, _: &Perturbation) {
        self.0.push(applied);
    }
}

#[test]
fn encoding_round_trips_and_the_kind_has_the_proto_number() {
    let original = p(7, 90, 1, 12345);
    let mut bytes = Vec::new();
    original.encode(&mut bytes);
    let mut r = Reader::new(&bytes);
    assert_eq!(Perturbation::decode(&mut r), Ok(original));
    assert!(r.finish().is_ok());
    assert_eq!(PerturbationKind::AddInorganic.number(), 1);
}

#[test]
fn every_element_round_trips_by_its_proto_number() {
    for element in Element::ALL {
        let original = Perturbation {
            element,
            ..p(0, 1, 0, 1)
        };
        let mut bytes = Vec::new();
        original.encode(&mut bytes);
        assert_eq!(Perturbation::decode(&mut Reader::new(&bytes)), Ok(original));
    }
}

#[test]
fn forged_bytes_are_errors_and_never_panic() {
    let mut good = Vec::new();
    p(1, 2, 0, 5).encode(&mut good);
    // Every truncation is an error.
    for len in 0..good.len() {
        assert!(matches!(
            Perturbation::decode(&mut Reader::new(&good[..len])),
            Err(PerturbationError::Encoding(_))
        ));
    }
    // Unknown kinds, including 0 ("unspecified" in the proto), are typed errors.
    for kind in [0_u32, 2, 99, u32::MAX] {
        let mut bytes = good.clone();
        bytes[16..20].copy_from_slice(&kind.to_le_bytes());
        assert_eq!(
            Perturbation::decode(&mut Reader::new(&bytes)),
            Err(PerturbationError::UnsupportedKind(kind))
        );
    }
    // Element numbers other than 1, 2 and 3.
    for element in [0_u8, 4, 255] {
        let mut bytes = good.clone();
        bytes[30] = element;
        assert_eq!(
            Perturbation::decode(&mut Reader::new(&bytes)),
            Err(PerturbationError::UnknownElement(element))
        );
    }
    // A negative amount.
    let mut bytes = good.clone();
    bytes[31..35].copy_from_slice(&(-1_i32).to_le_bytes());
    assert_eq!(
        Perturbation::decode(&mut Reader::new(&bytes)),
        Err(PerturbationError::NegativeAmount)
    );
    // Every single-byte change decodes or errors, never panics.
    for at in 0..good.len() {
        for value in [0_u8, 1, 0x7f, 0x80, 0xff] {
            let mut bytes = good.clone();
            bytes[at] = value;
            let _ = Perturbation::decode(&mut Reader::new(&bytes));
        }
    }
}

#[test]
fn check_target_rejects_a_missing_tile_an_off_patch_cell_and_a_negative_amount() {
    assert_eq!(p(0, 1, 0, 1).check_target(2), Ok(()));
    assert_eq!(
        p(0, 1, 2, 1).check_target(2),
        Err(PerturbationError::TileOutOfRange { tile: 2 })
    );
    let off = Perturbation {
        x: 128,
        ..p(0, 1, 0, 1)
    };
    assert_eq!(
        off.check_target(2),
        Err(PerturbationError::CellOutOfRange { x: 128, y: 4 })
    );
    assert_eq!(
        p(0, 1, 0, -1).check_target(2),
        Err(PerturbationError::NegativeAmount)
    );
}

#[test]
fn a_perturbation_adds_its_amount_in_its_tick_and_is_reported_once() {
    let mut w = world();
    let before = pool(&w, 1, Element::Nitrogen);
    let other = pool(&w, 0, Element::Nitrogen);
    let mut seen = Seen::default();
    w.step_with(1, &[p(0, 1, 1, 1000)], &mut seen)
        .expect("applies");
    assert_eq!(
        pool(&w, 1, Element::Nitrogen).to_raw(),
        before.to_raw() + 1000
    );
    assert_eq!(pool(&w, 0, Element::Nitrogen), other);
    assert_eq!(
        seen.0,
        [AppliedPerturbation {
            tick: 1,
            kind: PerturbationKind::AddInorganic,
            tile: 1
        }]
    );
}

#[test]
fn a_perturbation_waits_for_its_tick() {
    let mut w = world();
    let before = pool(&w, 0, Element::Nitrogen);
    let mut seen = Seen::default();
    let due = [p(0, 3, 0, 500)];
    w.step_with(2, &due, &mut seen).expect("runs");
    assert_eq!(pool(&w, 0, Element::Nitrogen), before);
    assert_eq!(seen.0, []);
    w.step_with(1, &due, &mut seen).expect("runs");
    assert_eq!(
        pool(&w, 0, Element::Nitrogen).to_raw(),
        before.to_raw() + 500
    );
}

#[test]
fn entries_are_applied_in_apply_tick_tile_seq_order_and_the_sink_sees_them_in_that_order() {
    let mut w = world();
    let due = [p(5, 1, 0, 1), p(2, 1, 1, 1), p(9, 1, 1, 1), p(1, 2, 0, 1)];
    let mut seen = Seen::default();
    w.step_with(2, &due, &mut seen).expect("sorted");
    let order: Vec<(u64, u16)> = seen.0.iter().map(|a| (a.tick, a.tile)).collect();
    assert_eq!(order, [(1, 0), (1, 1), (1, 1), (2, 0)]);
}

#[test]
fn unsorted_or_past_entries_are_refused() {
    let mut w = world();
    let unsorted = [p(2, 1, 1, 1), p(1, 1, 0, 1)];
    assert_eq!(
        w.step_with(1, &unsorted, &mut ()),
        Err(PerturbationError::Unordered { seq: 1 })
    );
    let mut w = world();
    w.step(3);
    assert_eq!(
        w.step_with(1, &[p(4, 2, 0, 1)], &mut ()),
        Err(PerturbationError::Unordered { seq: 4 })
    );
}

#[test]
fn a_missing_tile_or_an_overflowing_pool_is_an_error_not_a_panic() {
    let mut w = world();
    assert_eq!(
        w.step_with(1, &[p(0, 1, 9, 1)], &mut ()),
        Err(PerturbationError::TileOutOfRange { tile: 9 })
    );
    let mut w = world();
    assert_eq!(
        w.step_with(1, &[p(0, 1, 0, i32::MAX)], &mut ()),
        Err(PerturbationError::PoolOverflow)
    );
}

#[test]
fn check_fits_sees_an_overflow_without_changing_anything() {
    let w = world();
    let tile = &w.state().tiles[0];
    assert_eq!(p(0, 1, 0, 1).check_fits(tile), Ok(()));
    assert_eq!(
        p(0, 1, 0, i32::MAX).check_fits(tile),
        Err(PerturbationError::PoolOverflow)
    );
    assert_eq!(
        p(0, 1, 0, -5).check_fits(tile),
        Err(PerturbationError::NegativeAmount)
    );
}

#[test]
fn without_perturbations_step_with_is_step() {
    let (mut a, mut b) = (world(), world());
    a.step(6);
    b.step_with(6, &[], &mut ()).expect("nothing to apply");
    assert_eq!(a.hash(), b.hash());
}

#[test]
fn every_error_names_what_was_wrong() {
    let errors = [
        PerturbationError::UnsupportedKind(9),
        PerturbationError::UnknownElement(7),
        PerturbationError::TileOutOfRange { tile: 3 },
        PerturbationError::CellOutOfRange { x: 200, y: 1 },
        PerturbationError::NegativeAmount,
        PerturbationError::PoolOverflow,
        PerturbationError::NotInFuture {
            apply_tick: 2,
            tick: 5,
        },
        PerturbationError::Unordered { seq: 4 },
        PerturbationError::Encoding(driftline_core::CanonError::Truncated),
    ];
    let texts: Vec<String> = errors.iter().map(ToString::to_string).collect();
    for needle in [
        "kind 9",
        "number 7",
        "tile 3",
        "(200, 1)",
        "negative",
        "overflow",
        "apply tick 2",
        "seq",
        "truncated",
    ] {
        assert!(
            texts.iter().any(|t| t.contains(needle)),
            "{needle}: {texts:?}"
        );
    }
    let sources: Vec<bool> = errors
        .iter()
        .map(|e| std::error::Error::source(e).is_some())
        .collect();
    assert_eq!(sources.iter().filter(|s| **s).count(), 1);
}

#[test]
fn applying_to_a_missing_cell_is_an_error() {
    let mut w = world();
    let off = Perturbation {
        x: 500,
        ..p(0, 1, 0, 1)
    };
    assert_eq!(
        w.step_with(1, &[off], &mut ()),
        Err(PerturbationError::CellOutOfRange { x: 500, y: 4 })
    );
}
