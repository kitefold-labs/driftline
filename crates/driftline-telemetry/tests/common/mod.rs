//! Shared fixtures for the telemetry tests.

// Each test binary uses a different part of these helpers.
#![allow(dead_code, unreachable_pub)]
use driftline_core::rules::Rules;
use driftline_core::{Condition, Gene, Genome, HomologyId, World};

/// Rules with room to divide and mutation rates high enough that genomes change.
pub const RULES: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n[speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n";

/// A world of 3 tiles and 60 founders each, that divides and mutates.
pub fn world(seed: u64) -> World {
    world_with_tau(seed, 16_384)
}

/// [`world`] with the species threshold `tau`, as raw `Fx` bits.
pub fn world_with_tau(seed: u64, tau: i64) -> World {
    let text = RULES.replace("tau_speciation = 16384", &format!("tau_speciation = {tau}"));
    let rules: Rules = text.parse().expect("valid rules");
    World::new(seed, &rules, 3, 60).expect("founders fit")
}

/// A one-gene genome that differs for each `n`.
pub fn genome(n: u64) -> Genome {
    let gene = Gene::connection(HomologyId(n), Condition::Always, 0, 1, 1);
    Genome::new(vec![gene]).expect("one gene")
}
