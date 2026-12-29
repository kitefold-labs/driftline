//! The metrics against hand-built censuses and, with the `test-protocol` feature, against
//! real seeded runs: the census builder, activity, MODES and the benchmark runner.

mod common;

use common::{genome, world};
use driftline_core::{BirthRecord, Fx, Genome, GenotypeId, GenotypeTable, NewGenotype, SpeciesId};
use driftline_telemetry::metrics::activity::component_activity;
use driftline_telemetry::metrics::modes::modes;
use driftline_telemetry::metrics::{Catalog, CensusBuilder, MetricsError, shadow_tree_config};
use driftline_telemetry::{CensusRow, GenotypeTree, Tier, census};

fn founders(rows: &[(u16, u32, u32)]) -> Vec<CensusRow> {
    rows.iter()
        .map(|&(tile, genotype, count)| CensusRow {
            tick: 0,
            tile,
            genotype,
            tier: Tier::Micro,
            count,
        })
        .collect()
}

fn id(n: u32) -> GenotypeId {
    GenotypeId(n)
}

/// The rows of a snapshot as `(tick, tile, genotype, count)`.
fn rows(census: &driftline_telemetry::metrics::Census) -> Vec<Vec<(u64, u16, u32, u32)>> {
    census
        .snapshots()
        .iter()
        .map(|s| {
            s.rows
                .iter()
                .map(|r| (r.tick, r.tile, r.genotype, r.count))
                .collect()
        })
        .collect()
}

#[test]
fn the_census_folds_founders_births_and_deaths_into_exact_rows() {
    let mut b = CensusBuilder::new(2, &founders(&[(0, 0, 2), (1, 0, 1)])).unwrap();
    b.birth(1, 0, id(1));
    b.death(3, 1, id(0)); // tile 1 empties
    b.birth(3, 0, id(1));
    let census = b.finish(5).unwrap();
    // Samples at 0 (founders), 2, 4. The tick-3 events show at 4, not at 2.
    assert_eq!(
        rows(&census),
        [
            vec![(0, 0, 0, 2), (0, 1, 0, 1)],
            vec![(2, 0, 0, 2), (2, 0, 1, 1), (2, 1, 0, 1)],
            vec![(4, 0, 0, 2), (4, 0, 1, 2)],
        ]
    );
    let totals = census.snapshots()[2].abundances();
    assert_eq!(totals.into_iter().collect::<Vec<_>>(), [(0, 2), (1, 2)]);
}

#[test]
fn an_event_on_a_sample_tick_belongs_to_that_sample() {
    let mut b = CensusBuilder::new(2, &founders(&[(0, 0, 1)])).unwrap();
    b.birth(2, 0, id(0));
    let census = b.finish(2).unwrap();
    assert_eq!(rows(&census)[1], [(2, 0, 0, 2)]);
}

#[test]
fn a_bad_event_stream_is_an_error_not_a_wrong_census() {
    assert!(matches!(
        CensusBuilder::new(0, &[]),
        Err(MetricsError::Census(_))
    ));
    let mut death_of_nobody = CensusBuilder::new(1, &founders(&[(0, 0, 1)])).unwrap();
    death_of_nobody.death(1, 0, id(7));
    assert!(matches!(
        death_of_nobody.finish(1),
        Err(MetricsError::Census(_))
    ));
    let mut backwards = CensusBuilder::new(1, &founders(&[(0, 0, 1)])).unwrap();
    backwards.birth(3, 0, id(0));
    backwards.birth(2, 0, id(0));
    assert!(matches!(backwards.finish(3), Err(MetricsError::Census(_))));
    let mut late = CensusBuilder::new(1, &founders(&[(0, 0, 1)])).unwrap();
    late.birth(9, 0, id(0));
    assert!(matches!(late.finish(3), Err(MetricsError::Census(_))));
}

#[test]
fn a_seeded_run_gives_a_census_whose_tile_sums_are_the_tile_populations() {
    let mut w = world(5);
    let mut b = CensusBuilder::new(7, &census::sample(0, &w.state().tiles)).unwrap();
    w.step_observed(40, &mut |tick, record| {
        b.birth(tick, record.tile, record.child);
    });
    let census = b.finish(40).unwrap();
    let last = census.snapshots().last().unwrap();
    assert_eq!(last.tick, 35);
    // Compare against a fresh run stopped at each sample tick.
    for snapshot in census.snapshots() {
        let mut again = world(5);
        again.step(snapshot.tick);
        assert_eq!(
            snapshot.rows,
            census::sample(snapshot.tick, &again.state().tiles)
        );
        for (tile, t) in again.state().tiles.iter().enumerate() {
            let sum: u32 = snapshot
                .rows
                .iter()
                .filter(|r| usize::from(r.tile) == tile)
                .map(|r| r.count)
                .sum();
            assert_eq!(sum, t.organisms.len());
        }
    }
}

fn catalog(entries: &[(u32, &[u64], u32)]) -> Catalog {
    let mut c = Catalog::default();
    for (genotype, genes, species) in entries {
        c.insert(*genotype, genes.to_vec(), *species);
    }
    c
}

/// Founders g0 x2 and g1; g2 born at 1, g1 dies at 2 and is born again at 3.
fn extinction_and_return() -> driftline_telemetry::metrics::Census {
    let mut b = CensusBuilder::new(1, &founders(&[(0, 0, 2), (0, 1, 1)])).expect("interval");
    b.birth(1, 0, id(2));
    b.death(2, 0, id(1));
    b.birth(3, 0, id(1));
    b.finish(4).expect("in order")
}

#[test]
fn genotype_activity_resets_on_extinction_and_restarts_on_return() {
    let c = catalog(&[(0, &[10, 11], 0), (1, &[10], 0), (2, &[11, 12], 0)]);
    let a = component_activity(&extinction_and_return(), &c, 2, 4).unwrap();
    // a(t): t1 g0=4 g1=2 g2=1; t2 g0=6 g2=2 (g1 reset); t3 g0=8 g1=1 g2=3; t4 10/2/4.
    let g = &a.genotypes;
    assert_eq!(g.len(), 2);
    assert_eq!(
        (
            g[0].window_end,
            g[0].total_activity,
            g[0].new_activity,
            g[0].active_components
        ),
        (2, 8, 7, 2)
    );
    assert_eq!(
        (
            g[1].window_end,
            g[1].total_activity,
            g[1].new_activity,
            g[1].active_components
        ),
        (4, 16, 8, 3)
    );
}

#[test]
fn gene_activity_sums_the_genotypes_that_share_a_gene() {
    let c = catalog(&[(0, &[10, 11], 0), (1, &[10], 0), (2, &[11, 12], 0)]);
    let a = component_activity(&extinction_and_return(), &c, 2, 4).unwrap();
    // Gene 10 is carried by g0 and g1, 11 by g0 and g2, 12 by g2. g1 dying does not end
    // gene 10: g0 still carries it. a(t): t2 10:8 11:8 12:2; t4 10:14 11:14 12:4.
    let g = &a.genes;
    assert_eq!(
        (
            g[0].total_activity,
            g[0].new_activity,
            g[0].active_components
        ),
        (18, 13, 3)
    );
    assert_eq!(
        (
            g[1].total_activity,
            g[1].new_activity,
            g[1].active_components
        ),
        (32, 14, 3)
    );
}

#[test]
fn a_gene_that_goes_extinct_restarts_its_history() {
    // g1 alone carries gene 20; it dies at 1 and returns at 2.
    let mut b = CensusBuilder::new(1, &founders(&[(0, 0, 1), (0, 1, 1)])).unwrap();
    b.death(1, 0, id(1));
    b.birth(2, 0, id(1));
    let census = b.finish(3).unwrap();
    let c = catalog(&[(0, &[10], 0), (1, &[10, 20], 0)]);
    let a = component_activity(&census, &c, 1, 3).unwrap();
    // Gene 10 is always carried: 2, 3, 5, 7. Gene 20: 1, gone, 1, 2 (restarts at 2).
    // Totals per window: t1 3, t2 5 + 1, t3 7 + 2.
    let totals: Vec<u64> = a.genes.iter().map(|w| w.total_activity).collect();
    assert_eq!(totals, [3, 6, 9]);
    // Windows with a single step: new activity is that step's abundance sum.
    let new: Vec<u64> = a.genes.iter().map(|w| w.new_activity).collect();
    assert_eq!(new, [1, 3, 3]);
}

#[test]
fn a_census_naming_an_unknown_genotype_is_an_error() {
    let c = catalog(&[(0, &[1], 0)]);
    let census = extinction_and_return();
    assert_eq!(
        component_activity(&census, &c, 2, 4),
        Err(MetricsError::UnknownGenotype(1))
    );
    assert_eq!(
        modes(&census, &c, 2, 4).unwrap_err(),
        MetricsError::UnknownGenotype(1)
    );
}

fn growing() -> (driftline_telemetry::metrics::Census, Catalog) {
    let mut b = CensusBuilder::new(1, &founders(&[(0, 0, 2)])).expect("interval");
    b.birth(1, 0, id(1));
    b.birth(3, 0, id(2));
    let c = catalog(&[(0, &[1, 2], 0), (1, &[1, 2, 3], 0), (2, &[1, 2, 3, 4], 1)]);
    (b.finish(4).expect("in order"), c)
}

#[test]
fn modes_of_a_growing_census_have_exact_values_and_are_not_flat() {
    let (census, catalog) = growing();
    let m = modes(&census, &catalog, 2, 4).unwrap();
    assert_eq!(m.change, [2, 2]);
    assert_eq!(m.novelty, [2, 3], "the species of g2 counts as novel");
    assert_eq!(m.complexity, [152_917, 180_224]);
    assert_eq!(m.ecology, [60_182, 98_304]);
    assert_eq!(m.flat(), [false; 4]);
}

#[test]
fn modes_of_a_constant_census_are_flat() {
    let census = CensusBuilder::new(1, &founders(&[(0, 0, 2)]))
        .unwrap()
        .finish(4)
        .unwrap();
    let m = modes(&census, &catalog(&[(0, &[1, 2], 0)]), 2, 4).unwrap();
    assert_eq!(m.change, [0, 0]);
    assert_eq!(m.novelty, [0, 0]);
    assert_eq!(m.complexity, [2 << 16, 2 << 16]);
    assert_eq!(m.ecology, [0, 0]);
    assert_eq!(m.flat(), [true; 4]);
}

#[test]
fn the_flat_rule_looks_at_the_last_half_and_at_constancy() {
    let (census, catalog) = growing();
    let mut m = modes(&census, &catalog, 2, 4).unwrap();
    m.change = vec![5, 0, 0, 0];
    assert!(m.flat()[0], "all change was in the first half");
    m.change = vec![0, 0, 0, 1];
    assert!(!m.flat()[0]);
    m.complexity = vec![3, 3, 4];
    assert!(!m.flat()[2], "not constant");
    m.complexity = vec![3, 3, 3];
    assert!(m.flat()[2]);
}

#[test]
fn modes_pool_by_summing_and_refuse_unequal_lengths() {
    use driftline_telemetry::metrics::Modes;
    let (census, catalog) = growing();
    let one = modes(&census, &catalog, 2, 4).unwrap();
    let two = Modes::pool([&one, &one]).unwrap();
    assert_eq!(two.change, [4, 4]);
    assert_eq!(two.complexity, [305_834, 360_448]);
    let longer = modes(&census, &catalog, 1, 4).unwrap();
    assert!(matches!(
        Modes::pool([&one, &longer]),
        Err(MetricsError::Mismatch(_))
    ));
    assert!(matches!(Modes::pool([]), Err(MetricsError::Mismatch(_))));
}

#[test]
fn a_shadow_tree_keeps_a_genotype_that_dies_out_and_is_born_again() {
    // Built as `run_seed` builds the Shadow's tree.
    let mut table = GenotypeTable::new();
    let genomes: Vec<Genome> = (1..=2).map(genome).collect();
    for g in &genomes {
        table.intern(g.clone(), Fx::from_raw(1 << 14));
    }
    let ids = [GenotypeId(0), GenotypeId(1)];
    let mut tree = GenotypeTree::from_table(&table, 0, shadow_tree_config(), |_| 0);
    tree.on_release(1, ids[1]);
    assert_eq!(
        tree.node(ids[1]).unwrap().live_count,
        0,
        "extinct, still kept"
    );
    // The core table keeps the extinct genotype and reports it again when it comes back.
    tree.on_birth(
        2,
        &BirthRecord {
            tile: 0,
            parent: ids[0],
            parent_b: None,
            child: ids[1],
            born: Some(NewGenotype {
                hash: &genomes[1].hash(),
                genome: &genomes[1],
                species: SpeciesId(0),
            }),
            founded: None,
        },
    );
    assert_eq!(tree.node(ids[1]).unwrap().live_count, 1);
    let catalog = Catalog::from_tree(&tree);
    assert_eq!(catalog.genes(ids[1].0).unwrap(), [2]);
    assert_eq!(catalog.genes(ids[0].0).unwrap(), [1]);
}

#[cfg(feature = "test-protocol")]
mod runs {
    use super::MetricsError;
    use crate::common::RULES;
    use driftline_core::rules::Rules;
    use driftline_telemetry::metrics::{
        HealthMatrix, Provenance, RunParams, Verdict, run_benchmark, run_seed,
    };

    const SHAPE: (u16, u32) = (1, 50);

    fn rules() -> Rules {
        RULES.parse().expect("valid rules")
    }

    #[test]
    fn a_seed_run_measures_both_runs_and_is_deterministic() {
        let params = RunParams::overridden(200, 1);
        let a = run_seed(1, &rules(), SHAPE, &params).unwrap();
        assert_eq!(a, run_seed(1, &rules(), SHAPE, &params).unwrap());
        assert_eq!((a.seed, a.ticks), (1, 200));
        assert_eq!((a.live.genotypes.len(), a.live.genes.len()), (1, 1));
        assert_eq!(a.modes.change.len(), 10);
        // 50 founders on a tile of 400 that divides: Live grows, so it has new genotypes.
        assert!(a.live.genotypes[0].total_activity > 0);
        assert!(a.shadow.genotypes[0].total_activity > 0);
        assert_ne!(a, run_seed(2, &rules(), SHAPE, &params).unwrap());
    }

    #[test]
    fn a_bad_world_shape_is_a_typed_error() {
        let params = RunParams::overridden(10, 1);
        assert!(matches!(
            run_seed(1, &rules(), (1, 5_000), &params),
            Err(MetricsError::World(_))
        ));
    }

    fn matrix() -> HealthMatrix {
        run_benchmark(&rules(), SHAPE, &RunParams::overridden(100, 4)).expect("runs")
    }

    #[test]
    fn a_benchmark_run_is_a_deterministic_non_protocol_matrix_that_is_not_scored() {
        let m = matrix();
        assert_eq!(m, matrix());
        assert_eq!(
            m.provenance,
            Provenance::NonProtocol {
                ticks: 100,
                seed_count: 4
            }
        );
        assert_eq!(
            (m.adaptive_verdict, m.non_plateau_verdict),
            (Verdict::NotScored, Verdict::NotScored)
        );
        assert_eq!(
            m.seeds.iter().map(|s| s.seed).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        assert_eq!(m.adaptive.len(), 4);
        // Four seeds cannot reach p < 0.01 with the exact test, so a Micro row fails.
        assert_eq!(m.adaptive[0].verdict, Verdict::Fail);
        assert!(m.to_json().contains("\"seed_count\": 4"));
    }

    #[test]
    fn a_benchmark_with_no_seeds_is_an_error() {
        assert_eq!(
            run_benchmark(&rules(), SHAPE, &RunParams::overridden(10, 0)).unwrap_err(),
            MetricsError::SeedSet
        );
    }
}
