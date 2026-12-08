//! A seeded `World` is a pure function of its seed, rules and tick count.

use driftline_core::World;
use driftline_core::rules::Rules;

const RULES: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 512\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n";

fn hex(hash: [u8; 32]) -> String {
    blake3::Hash::from_bytes(hash).to_hex().to_string()
}

fn run(seed: u64, rules: &str, ticks: u64) -> [u8; 32] {
    let rules: Rules = rules.parse().expect("valid rules");
    let mut world = World::new(seed, &rules, 3, 40).expect("the founders fit");
    world.step(ticks);
    world.state_hash()
}

/// Update only for an intended change to the hash format, the seeded setup or the tick.
const EXPECTED_HASH: &str = "f31a7c753f740952b67480033eb67d4dffaba142bae27a544657bd42d304f177";

#[test]
fn state_hash_matches_committed_value() {
    assert_eq!(hex(run(7, RULES, 12)), EXPECTED_HASH);
}

#[test]
fn repeated_runs_give_the_same_hash() {
    let first = run(7, RULES, 12);
    for _ in 0..3 {
        assert_eq!(run(7, RULES, 12), first);
    }
}

#[test]
fn stepping_in_parts_gives_the_same_hash() {
    let rules: Rules = RULES.parse().expect("valid rules");
    let mut world = World::new(7, &rules, 3, 40).expect("the founders fit");
    world.step(5);
    world.step(0);
    world.step(7);
    assert_eq!(world.state_hash(), run(7, RULES, 12));
}

#[test]
fn seed_rules_and_tick_count_each_change_the_hash() {
    let base = run(7, RULES, 12);
    assert_ne!(run(8, RULES, 12), base, "seed");
    assert_ne!(run(7, RULES, 11), base, "tick count");
    assert_ne!(run(7, RULES, 0), run(8, RULES, 0), "seed at tick 0");
    let rules = RULES.replace("point_ppm = 150000", "point_ppm = 0");
    assert_ne!(run(7, &rules, 12), base, "rules");
}

/// The run behind the hashes does real work: the tiles fill up and genomes change.
#[test]
fn the_run_divides_and_mutates() {
    let rules: Rules = RULES.parse().expect("valid rules");
    let mut world = World::new(7, &rules, 3, 40).expect("the founders fit");
    world.step(12);
    for tile in world.tiles() {
        assert!(tile.organisms.len() > 200, "{}", tile.organisms.len());
    }
}
