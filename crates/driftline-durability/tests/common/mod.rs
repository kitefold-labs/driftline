//! Shared setup for the durability tests.

#![allow(dead_code, reason = "each test crate uses only some of this")]

use std::path::Path;

use driftline_core::micro::Element;
use driftline_core::observe::AppliedPerturbation;
use driftline_core::{BirthRecord, EpochStart, Observer, Perturbation};
use driftline_durability::{Config, Durable, Request, Shape};

/// Founders and tiles small enough to run in a blink; births go on for the first 7 ticks.
pub(crate) const SHAPE: Shape = Shape {
    seed: 11,
    tiles: 2,
    organisms: 6,
};
pub(crate) const MACRO: u64 = 2;
pub(crate) const TAU_SMALL: i64 = 1;
pub(crate) const TAU_DEFAULT: i64 = 16384;

pub(crate) fn rules_text(tau: i64) -> String {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n\
     [speciation]\ntau_speciation = {tau}\nunshared_take_ppm = 500000\n"
    )
}

pub(crate) fn cfg(checkpoint_every: u64) -> Config {
    Config {
        macro_tick: MACRO,
        checkpoint_every,
        ..Config::new("test-sha")
    }
}

/// Everything an observer is told.
#[derive(Default, Debug)]
pub(crate) struct Events {
    pub(crate) births: u64,
    pub(crate) perturbations: Vec<AppliedPerturbation>,
    pub(crate) epochs: Vec<EpochStart>,
}

impl Observer for Events {
    fn birth(&mut self, _: u64, _: &BirthRecord<'_>) {
        self.births += 1;
    }
    fn perturbation(&mut self, applied: AppliedPerturbation, _: &Perturbation) {
        self.perturbations.push(applied);
    }
    fn epoch(&mut self, start: EpochStart) {
        self.epochs.push(start);
    }
}

pub(crate) fn request(apply_tick: u64, tile: u16, amount: i32) -> Request {
    Request {
        apply_tick,
        kind: 1,
        tile,
        x: 1,
        y: 2,
        element: Element::Carbon,
        amount,
    }
}

pub(crate) fn create(dir: &Path, tau: i64, every: u64) -> Durable {
    Durable::create(dir, rules_text(tau).as_bytes(), SHAPE, cfg(every), &mut ()).expect("creates")
}

/// The state hash and chained root of a run that was never interrupted: `ticks` ticks with
/// the perturbations submitted up front, and a rules change queued at once if given.
pub(crate) fn clean(
    dir: &Path,
    tau: i64,
    ticks: u64,
    perturbations: &[Request],
    change: Option<i64>,
) -> ([u8; 32], [u8; 32]) {
    let mut d = create(dir, tau, 2);
    for p in perturbations {
        d.submit(*p).expect("submits");
    }
    if let Some(tau) = change {
        d.queue_rules(rules_text(tau).into_bytes()).expect("queues");
    }
    d.run(ticks, &mut ()).expect("runs");
    (d.world().hash(), d.root())
}
