//! A seeded `World` is a pure function of its seed, rules, shape and tick count.

use driftline_core::World;
use driftline_core::rules::Rules;

/// Room for the 60 founders to divide for a few ticks, with mutation rates high enough
/// that genomes change on the way.
const RULES: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n[speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n";

fn run(seed: u64, ticks: u64) -> [u8; 32] {
    let rules: Rules = RULES.parse().expect("valid rules");
    let mut world = World::new(seed, &rules, 3, 60).expect("founders fit");
    world.step(ticks);
    world.hash()
}

#[test]
fn same_seed_rules_and_ticks_give_the_same_hash_on_every_run() {
    let first = run(7, 6);
    for _ in 0..3 {
        assert_eq!(run(7, 6), first);
    }
}

#[test]
fn stepping_in_parts_gives_the_same_hash_as_stepping_at_once() {
    let rules: Rules = RULES.parse().expect("valid rules");
    let mut world = World::new(7, &rules, 3, 60).expect("founders fit");
    world.step(2);
    world.step(0);
    world.step(4);
    assert_eq!(world.hash(), run(7, 6));
}

#[test]
fn a_different_seed_gives_a_different_hash() {
    assert_ne!(run(7, 0), run(8, 0));
    assert_ne!(run(7, 6), run(8, 6));
}

#[test]
fn a_different_tick_count_gives_a_different_hash() {
    assert_ne!(run(7, 5), run(7, 6));
}

#[test]
fn different_rules_give_a_different_hash() {
    let tighter: Rules = RULES
        .replace("max_store = 512", "max_store = 256")
        .parse()
        .expect("valid rules");
    let mut world = World::new(7, &tighter, 3, 60).expect("founders fit");
    world.step(6);
    assert_ne!(world.hash(), run(7, 6));
}

#[test]
fn step_observed_reports_every_birth_and_matches_step() {
    let rules: Rules = RULES.parse().expect("valid rules");
    let mut world = World::new(7, &rules, 3, 60).expect("founders fit");
    let founders = world.state().genotypes.len();
    let (mut births, mut new) = (0_u32, 0_u32);
    world.step_observed(6, &mut |tick, r| {
        assert!((1..=6).contains(&tick) && r.tile < 3);
        births += 1;
        assert_eq!(r.born.is_some(), r.is_new);
        assert!(r.parent_b.is_none());
        if let Some(born) = r.born {
            new += 1;
            assert_eq!(r.child.0, founders + new - 1, "new ids are dense");
            assert_eq!(born.genome.hash(), *born.hash);
        }
    });
    assert!(births > 0 && new > 0, "the run must exercise births");
    assert_eq!(world.state().genotypes.len(), founders + new);
    assert_eq!(world.hash(), run(7, 6));
    for (id, g) in world
        .state()
        .genotypes
        .iter()
        .filter(|(id, _)| id.0 >= founders)
    {
        assert_eq!(g.hash, g.genome.hash(), "{id:?}");
    }
}
