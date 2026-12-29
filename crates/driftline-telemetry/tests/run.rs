//! A seeded world driven through the hook into tree, census and store.

mod common;

use driftline_core::GenotypeId;
use driftline_telemetry::{QueryLimits, SimEvent, Telemetry, TelemetryConfig, TelemetryStore};

fn config() -> TelemetryConfig {
    TelemetryConfig {
        census_interval: 2,
        ..TelemetryConfig::default()
    }
}

fn run(seed: u64, ticks: u64) -> (driftline_core::World, Telemetry) {
    let mut world = common::world(seed);
    let mut telemetry = Telemetry::new(&world, config());
    telemetry.run(&mut world, ticks);
    (world, telemetry)
}

#[test]
fn the_tree_matches_the_core_table_after_a_run() {
    let (world, telemetry) = run(7, 8);
    let table = &world.state().genotypes;
    let tree = telemetry.tree();
    assert!(table.len() > 3, "the run must create genotypes");
    assert_eq!(
        u32::try_from(tree.nodes().count()).expect("fits"),
        table.len()
    );
    for (id, g) in table.iter() {
        let node = tree
            .node(id)
            .expect("nothing has gone extinct, so nothing was folded");
        assert_eq!(node.live_count, g.live_count, "{id:?}");
        assert_eq!(tree.genome(id), Some(&g.genome), "genome by id {id:?}");
        assert_eq!(
            tree.genome_by_hash(&g.hash),
            Some(&g.genome),
            "genome by hash {id:?}"
        );
        assert_eq!(tree.hash(id), Some(&g.hash));
    }
}

#[test]
fn created_events_are_emitted_for_founders_then_births_with_real_hashes() {
    let (world, telemetry) = run(7, 8);
    let table = &world.state().genotypes;
    let created: Vec<_> = telemetry
        .tree()
        .events()
        .iter()
        .filter_map(|e| match e {
            SimEvent::GenotypeCreated {
                tick,
                genotype,
                hash,
                parent_a,
                ..
            } => Some((*tick, *genotype, *hash, *parent_a)),
            SimEvent::SpeciesFounded { .. } => None,
            other => panic!("only creations and species are emitted by a run: {other:?}"),
        })
        .collect();
    assert_eq!(created.len(), usize::try_from(table.len()).expect("fits"));
    assert!(
        created
            .windows(2)
            .all(|w| w[0].0 <= w[1].0 && w[0].1 < w[1].1)
    );
    for (tick, id, hash, parent) in &created {
        assert_eq!(*hash, table.get(*id).expect("in table").genome.hash());
        assert_eq!(parent.is_none(), *tick == 0, "only founders are roots");
    }
    assert!(created.iter().any(|c| c.0 > 0));
}

#[test]
fn telemetry_started_on_a_world_under_way_dates_its_roots_to_that_tick() {
    let mut world = common::world(7);
    world.step(1);
    let mut telemetry = Telemetry::new(&world, config());
    let roots = usize::try_from(world.state().genotypes.len()).expect("fits");
    telemetry.run(&mut world, 7);
    let created: Vec<_> = telemetry
        .tree()
        .events()
        .iter()
        .filter_map(|e| match e {
            SimEvent::GenotypeCreated { tick, parent_a, .. } => Some((*tick, parent_a.is_none())),
            SimEvent::SpeciesFounded {
                tick,
                parent_species,
                ..
            } => {
                assert_eq!(*tick == 1, parent_species.is_none());
                None
            }
            other => panic!("only creations and species are emitted by a run: {other:?}"),
        })
        .collect();
    assert!(created.len() > roots, "the run must create genotypes");
    assert!(created[..roots].iter().all(|c| *c == (1, true)));
    assert!(created[roots..].iter().all(|c| c.0 > 1 && !c.1));
}

#[test]
fn census_is_sampled_on_the_interval_and_sums_to_the_population() {
    let (world, telemetry) = run(7, 8);
    let rows = telemetry.census();
    let sampled: std::collections::BTreeSet<u64> = rows.iter().map(|r| r.tick).collect();
    assert_eq!(sampled.into_iter().collect::<Vec<_>>(), [0, 2, 4, 6, 8]);
    let last: u32 = rows.iter().filter(|r| r.tick == 8).map(|r| r.count).sum();
    let population: u32 = world.state().tiles.iter().map(|t| t.organisms.len()).sum();
    assert_eq!(last, population);
    assert!(
        rows.windows(2)
            .all(|w| (w[0].tick, w[0].tile, w[0].genotype) < (w[1].tick, w[1].tile, w[1].genotype))
    );
}

#[test]
fn a_zero_interval_turns_the_census_off() {
    let mut world = common::world(7);
    let mut telemetry = Telemetry::new(
        &world,
        TelemetryConfig {
            census_interval: 0,
            ..TelemetryConfig::default()
        },
    );
    telemetry.run(&mut world, 3);
    assert_eq!(telemetry.census(), []);
}

#[test]
fn old_rows_are_compacted_on_macro_boundaries_while_the_run_goes() {
    let mut world = common::world(7);
    let cfg = TelemetryConfig {
        census_interval: 1,
        hot_ticks: 2,
        macro_ticks: 4,
        ..config()
    };
    let mut telemetry = Telemetry::new(&world, cfg);
    telemetry.run(&mut world, 8);
    let ticks: std::collections::BTreeSet<u64> =
        telemetry.census().iter().map(|r| r.tick).collect();
    // At tick 8 the hot ticks are 7 and 8; windows [0,4) and [4,8) keep ticks 3 and 6.
    assert_eq!(ticks.into_iter().collect::<Vec<_>>(), [3, 6, 7, 8]);
}

#[test]
fn old_rows_are_compacted_when_samples_step_over_the_macro_boundaries() {
    let mut world = common::world(7);
    let cfg = TelemetryConfig {
        census_interval: 3,
        hot_ticks: 2,
        macro_ticks: 4,
        ..config()
    };
    let mut telemetry = Telemetry::new(&world, cfg);
    telemetry.run(&mut world, 9);
    let ticks: std::collections::BTreeSet<u64> =
        telemetry.census().iter().map(|r| r.tick).collect();
    // Samples are at 0, 3, 6 and 9, none on a boundary after 0; window [0,4) keeps tick 3.
    assert_eq!(ticks.into_iter().collect::<Vec<_>>(), [3, 6, 9]);
}

fn dump(telemetry: &Telemetry) -> Vec<String> {
    let store = TelemetryStore::build(telemetry, QueryLimits::default()).expect("builds");
    [
        "SELECT * FROM genotypes ORDER BY genotype",
        "SELECT * FROM census",
        "SELECT * FROM events",
        "SELECT * FROM extinct_clades",
    ]
    .iter()
    .map(|sql| format!("{:?}", store.query(sql).expect("runs")))
    .collect()
}

#[test]
fn two_runs_with_one_seed_give_identical_tables_and_another_seed_does_not() {
    let (_, a) = run(7, 8);
    let (_, b) = run(7, 8);
    let (_, c) = run(8, 8);
    assert_eq!(dump(&a), dump(&b));
    assert_ne!(dump(&a), dump(&c));
}

#[test]
fn the_store_holds_what_the_telemetry_holds() {
    let (_, mut telemetry) = run(7, 8);
    telemetry.tree_mut().record(SimEvent::Perturbation {
        tick: 9,
        kind: 1,
        tile: 2,
    });
    telemetry.tree_mut().record(SimEvent::EpochTransition {
        tick: 9,
        epoch_id: 3,
    });
    telemetry.tree_mut().record(SimEvent::SpeciesFounded {
        tick: 9,
        species: 900,
        parent_species: Some(2),
        founder: GenotypeId(0),
    });
    let store = TelemetryStore::build(&telemetry, QueryLimits::default()).expect("builds");
    let one = |sql: &str| store.query(sql).expect("runs").rows[0][0].clone();
    assert_eq!(
        one("SELECT count(*) FROM genotypes"),
        telemetry.tree().nodes().count().to_string()
    );
    assert_eq!(
        one("SELECT count(*) FROM census"),
        telemetry.census().len().to_string()
    );
    assert_eq!(
        one("SELECT count(*) FROM events"),
        telemetry.tree().events().len().to_string()
    );
    assert_eq!(one("SELECT sum(count) FROM census WHERE tick = 8"), {
        let n: u32 = telemetry
            .census()
            .iter()
            .filter(|r| r.tick == 8)
            .map(|r| r.count)
            .sum();
        n.to_string()
    });
    let hash = telemetry
        .tree()
        .hash(GenotypeId(0))
        .expect("founder")
        .iter()
        .fold(String::new(), |s, b| s + &format!("{b:02x}"));
    assert_eq!(one("SELECT hash FROM genotypes WHERE genotype = 0"), hash);
    assert_eq!(
        one("SELECT perturbation_kind FROM events WHERE event = 'Perturbation'"),
        "1"
    );
    assert_eq!(
        one("SELECT epoch_id FROM events WHERE event = 'EpochTransition'"),
        "3"
    );
    assert_eq!(
        one("SELECT parent_species FROM events WHERE species = 900"),
        "2"
    );
    let result = store
        .query("SELECT genotype, parent_a FROM genotypes WHERE genotype = 0")
        .expect("runs");
    assert_eq!(result.columns, ["genotype", "parent_a"]);
    assert_eq!(result.rows, [["0", "NULL"]]);
}
