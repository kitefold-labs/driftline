use super::*;
use crate::gene::{Condition, Gene, HomologyId};
use crate::genome::Genome;
use crate::genotypes::GenotypeTable;
use crate::index::idx;
use crate::world::{FOUNDER_SALT, PATCH_SALT};

const SEED: u64 = 0x0D21_F71E_5EED_0018;

fn rules(max_per_tile: i64) -> Rules {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = {max_per_tile}\n\
         [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
         [division]\nmin_energy = 8\nmin_store = 2\n\
         [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
         deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n\
         [speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n"
    )
    .parse()
    .unwrap()
}

fn row(tick: u64, tile: u16, births: u32, deaths: u32) -> ShadowRow {
    ShadowRow {
        tick,
        tile,
        tier: ShadowTier::Micro,
        asexual_births: births,
        deaths,
    }
}

#[derive(Debug, Default)]
struct Recorder {
    births: Vec<(u64, u16, GenotypeId, GenotypeId)>,
    deaths: Vec<DeathRecord>,
}

impl ShadowSink for Recorder {
    fn birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
        self.births
            .push((tick, record.tile, record.parent, record.child));
    }
    fn death(&mut self, record: DeathRecord) {
        self.deaths.push(record);
    }
}

fn run(rows: &[ShadowRow], to_tick: u64) -> Result<(ShadowOutcome, Recorder), ShadowError> {
    let mut sink = Recorder::default();
    let outcome = ShadowControl::run(SEED, &rules(200), 2, 20, rows, to_tick, &mut sink)?;
    Ok((outcome, sink))
}

#[test]
fn the_shadow_salt_differs_from_every_other_salt_in_use() {
    assert_ne!(SHADOW_SALT, MUTATION_SALT);
    assert_ne!(SHADOW_SALT, PATCH_SALT);
    assert_ne!(SHADOW_SALT, FOUNDER_SALT);
    // The top half of the salt space belongs to mutation.
    const { assert!(SHADOW_SALT < MUTATION_SALT) };
}

#[test]
fn births_only_deaths_only_and_both_change_a_tile_by_the_row_arithmetic() {
    let rows = [
        row(1, 0, 5, 0),
        row(2, 0, 0, 7),
        row(3, 1, 4, 6),
        row(5, 0, 3, 2),
    ];
    let (outcome, sink) = run(&rows, 6).unwrap();
    assert_eq!(outcome.tick, 6);
    assert_eq!(outcome.tile_counts, [20 + 5 - 7 + 3 - 2, 20 + 4 - 6]);
    assert_eq!(sink.births.len(), 12);
    assert_eq!(sink.deaths.len(), 15);
}

#[test]
fn per_tile_population_always_equals_the_row_arithmetic() {
    // A property check over many seeded row sets: deaths never exceed the population.
    for salt in 0..40_u64 {
        let mut pop = [20_u32, 20];
        let mut rows = Vec::new();
        let mut state = salt.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = |n: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            u32::try_from(state % u64::from(n)).unwrap()
        };
        for tick in 1..=8 {
            for tile in 0..2_u16 {
                let p = &mut pop[idx(u32::from(tile))];
                let deaths = next(*p + 1);
                let births = if *p == deaths { 0 } else { next(15) };
                *p = *p - deaths + births;
                if deaths + births > 0 {
                    rows.push(row(tick, tile, births, deaths));
                }
            }
        }
        let (outcome, _) = run(&rows, 8).unwrap();
        assert_eq!(outcome.tile_counts, pop, "row set {salt}");
    }
}

#[test]
fn every_death_is_reported_once_with_its_tick_tile_and_genotype() {
    let (outcome, sink) = run(&[row(2, 1, 0, 9)], 2).unwrap();
    assert_eq!(sink.deaths.len(), 9);
    assert!(sink.deaths.iter().all(|d| d.tick == 2 && d.tile == 1));
    // Founders hold genotypes 0 to 3 in turn, five organisms each.
    let mut by_genotype = [5_u32; 4];
    for d in &sink.deaths {
        by_genotype[idx(d.genotype.0)] -= 1;
    }
    assert_eq!(by_genotype.iter().sum::<u32>(), 11);
    assert_eq!(outcome.tile_counts, [20, 11]);
}

#[test]
fn deaths_are_distinct_organisms() {
    // Killing a whole tile leaves it empty, which only distinct victims can do.
    let (outcome, sink) = run(&[row(1, 0, 0, 20)], 1).unwrap();
    assert_eq!(outcome.tile_counts, [0, 20]);
    assert_eq!(sink.deaths.len(), 20);
    assert_eq!(outcome.live_genotypes, 4);
}

#[test]
fn the_same_inputs_give_the_same_hash_and_another_seed_does_not() {
    let rows = [row(1, 0, 6, 3), row(2, 1, 4, 4)];
    let (a, _) = run(&rows, 3).unwrap();
    let (b, _) = run(&rows, 3).unwrap();
    assert_eq!(a, b);
    let mut sink = Recorder::default();
    let other = ShadowControl::run(SEED + 1, &rules(200), 2, 20, &rows, 3, &mut sink).unwrap();
    assert_ne!(a.hash, other.hash);
}

#[test]
fn a_repeated_parent_does_not_repeat_its_mutation() {
    // One survivor, so every birth has the same parent. Mutation rates are high enough
    // that identical keys would give identical children and no new genotype after the first.
    let mut sink = Recorder::default();
    ShadowControl::run(SEED, &rules(200), 1, 1, &[row(1, 0, 30, 0)], 1, &mut sink).unwrap();
    let children: std::collections::BTreeSet<_> = sink.births.iter().map(|b| b.3).collect();
    assert!(children.len() > 3, "{} distinct children", children.len());
}

#[test]
fn selection_does_not_depend_on_the_genes() {
    // Two worlds of the same shape whose founders carry different genes.
    let gene =
        |id: u64, weight: i16| Gene::connection(HomologyId(id), Condition::Always, 1, 2, weight);
    let altered = |offset: i16| {
        let mut table = GenotypeTable::new();
        for i in 0..4 {
            table.intern(
                Genome::new(vec![gene(i, offset + i16::try_from(i).unwrap())]).unwrap(),
                rules(200).speciation.tau(),
            );
        }
        table
    };
    let build = |offset: i16| {
        let mut world = World::new(SEED, &rules(200), 1, 40).unwrap();
        let (_, state) = world.parts_mut();
        let mut table = altered(offset);
        for tile in &state.tiles {
            for i in 0..tile.organisms.len() {
                table.retain(GenotypeId(tile.organisms.get(i).genotype));
            }
        }
        // `intern` gave each genome a count of 1 on top of the retains below.
        for i in 0..4 {
            table.release(GenotypeId(i));
        }
        state.genotypes = table;
        world
    };
    let (mut a, mut b) = (build(100), build(-300));
    for tick in 1..=4 {
        let r = row(tick, 0, 6, 5);
        apply(&mut a, &r, &mut Recorder::default()).unwrap();
        apply(&mut b, &r, &mut Recorder::default()).unwrap();
        let (sa, sb) = (a.state(), b.state());
        let (oa, ob) = (&sa.tiles[0].organisms, &sb.tiles[0].organisms);
        assert_eq!(oa.ids(), ob.ids(), "tick {tick}");
        assert_eq!(oa.xs(), ob.xs());
        assert_eq!(
            (0..oa.len()).map(|i| oa.get(i).energy).collect::<Vec<_>>(),
            (0..ob.len()).map(|i| ob.get(i).energy).collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_parent_drawn_many_times_never_goes_negative() {
    // One survivor divides 20 times: its stores halve each time and stay at or above 0.
    let mut world = World::new(SEED, &rules(200), 1, 1).unwrap();
    apply(&mut world, &row(1, 0, 20, 0), &mut Recorder::default()).unwrap();
    let organisms = &world.state().tiles[0].organisms;
    assert_eq!(organisms.len(), 21);
    assert!((0..organisms.len()).all(|i| {
        let o = organisms.get(i);
        [o.energy, o.c, o.n, o.p].iter().all(|v| v.to_raw() >= 0)
    }));
}

#[test]
fn bad_rows_are_errors_and_say_where() {
    assert_eq!(
        run(&[row(1, 0, 0, 21)], 1).unwrap_err(),
        ShadowError::NoVictim { tick: 1, tile: 0 }
    );
    assert_eq!(
        run(&[row(1, 0, 1, 20)], 1).unwrap_err(),
        ShadowError::NoParent { tick: 1, tile: 0 }
    );
    let invalid = |tick, tile| ShadowError::InvalidRow { tick, tile };
    // Out of order, a repeated key, tick 0, past the run, a missing tile, over capacity.
    assert_eq!(
        run(&[row(2, 0, 1, 0), row(1, 0, 1, 0)], 2).unwrap_err(),
        invalid(1, 0)
    );
    assert_eq!(
        run(&[row(1, 0, 1, 0), row(1, 0, 1, 0)], 2).unwrap_err(),
        invalid(1, 0)
    );
    assert_eq!(run(&[row(0, 0, 1, 0)], 2).unwrap_err(), invalid(0, 0));
    assert_eq!(run(&[row(3, 0, 1, 0)], 2).unwrap_err(), invalid(3, 0));
    assert_eq!(run(&[row(1, 2, 1, 0)], 2).unwrap_err(), invalid(1, 2));
    assert_eq!(run(&[row(1, 0, 181, 0)], 1).unwrap_err(), invalid(1, 0));
    let meso = ShadowRow {
        tier: ShadowTier::Meso,
        ..row(1, 0, 1, 0)
    };
    assert_eq!(
        run(&[meso], 1).unwrap_err(),
        ShadowError::Unsupported("meso tier")
    );
    // More founders than the rules allow.
    let mut sink = Recorder::default();
    let error = ShadowControl::run(SEED, &rules(10), 1, 20, &[], 1, &mut sink).unwrap_err();
    assert!(matches!(
        error,
        ShadowError::World(WorldError::TooManyOrganisms { .. })
    ));
}

#[test]
fn errors_describe_themselves() {
    let errors = [
        ShadowError::World(WorldError::TooManyOrganisms {
            organisms: 2,
            max: 1,
        }),
        ShadowError::NoParent { tick: 3, tile: 4 },
        ShadowError::NoVictim { tick: 3, tile: 4 },
        ShadowError::InvalidRow { tick: 3, tile: 4 },
        ShadowError::Unsupported("migrations_in"),
    ];
    for error in errors {
        assert_ne!(error.to_string(), "");
    }
    assert!(
        ShadowError::NoParent { tick: 3, tile: 4 }
            .to_string()
            .contains("tick 3, tile 4")
    );
    assert!(
        ShadowError::Unsupported("migrations_in")
            .to_string()
            .contains("migrations_in")
    );
}
