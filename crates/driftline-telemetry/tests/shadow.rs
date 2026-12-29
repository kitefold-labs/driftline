//! The shadow control against the tape: comparison, the row mapping, the recorder counting
//! deaths, equality with a live run, and a tree fed with deaths.

mod common;

use common::RULES;
use driftline_core::rules::Rules;
use driftline_core::{
    BirthRecord, DeathRecord, GenotypeId, GenotypeTable, NewGenotype, ShadowControl, ShadowError,
    ShadowRow, ShadowSink, ShadowTier, SpeciesId,
};
use driftline_telemetry::{
    Counts, GenotypeTree, TapeMismatch, TapeRecorder, TapeRow, TelemetryConfig, Tier, compare,
    shadow_rows,
};

/// A column's name and a function that makes it non-zero.
type Column = (&'static str, fn(&mut Counts));

const SEED: u64 = 11;
const TILES: u16 = 3;
const ORGANISMS: u32 = 60;

fn rules() -> Rules {
    RULES.parse().expect("valid rules")
}

fn row(tick: u64, tile: u16, births: u32, deaths: u32) -> TapeRow {
    TapeRow {
        tick,
        tile,
        tier: Tier::Micro,
        counts: Counts {
            asexual_births: births,
            deaths,
            ..Counts::default()
        },
    }
}

/// Runs the shadow on `rows` and returns its own tape's rows.
fn shadow_tape(rows: &[TapeRow], to_tick: u64) -> Vec<TapeRow> {
    let mut recorder = TapeRecorder::new();
    ShadowControl::run(
        SEED,
        &rules(),
        TILES,
        ORGANISMS,
        &shadow_rows(rows).expect("supported rows"),
        to_tick,
        &mut recorder,
    )
    .expect("the shadow runs");
    recorder.finish().expect("in order").rows().to_vec()
}

#[test]
fn compare_reports_the_first_differing_column_of_each_kind() {
    let base = row(3, 1, 4, 2);
    assert_eq!(compare(&[base], &[base]), Ok(()));
    assert_eq!(compare(&[], &[]), Ok(()));
    let columns: [Column; 8] = [
        ("asexual_births", |c| c.asexual_births += 1),
        ("sexual_births", |c| c.sexual_births += 1),
        ("deaths", |c| c.deaths += 1),
        ("migrations_in", |c| c.migrations_in += 1),
        ("migrations_out", |c| c.migrations_out += 1),
        ("promotions_out", |c| c.promotions_out += 1),
        ("promotions_in", |c| c.promotions_in += 1),
        ("abiogenesis", |c| c.abiogenesis += 1),
    ];
    for (name, bump) in columns {
        let mut other = base;
        bump(&mut other.counts);
        assert_eq!(
            compare(&[base], &[other]),
            Err(TapeMismatch {
                tick: 3,
                tile: 1,
                tier: Tier::Micro,
                column: name
            })
        );
    }
}

#[test]
fn compare_reports_a_row_on_one_side_only_at_that_row() {
    let (a, b, c) = (row(1, 0, 1, 0), row(2, 0, 1, 0), row(2, 1, 1, 0));
    let only = |tick, tile| TapeMismatch {
        tick,
        tile,
        tier: Tier::Micro,
        column: "row",
    };
    assert_eq!(compare(&[a, b], &[a]), Err(only(2, 0)));
    assert_eq!(compare(&[a], &[a, b]), Err(only(2, 0)));
    // A key on one side that sorts first is reported before a later difference.
    assert_eq!(compare(&[a, c], &[a, b, c]), Err(only(2, 0)));
    assert_eq!(compare(&[b], &[a, b]), Err(only(1, 0)));
    // The first of two differences is the one reported.
    let mut late = c;
    late.counts.deaths = 9;
    let mut early = a;
    early.counts.deaths = 9;
    assert_eq!(compare(&[a, c], &[early, late]).unwrap_err().tick, 1);
    assert!(only(2, 0).to_string().contains("tick 2, tile 0"));
}

#[test]
fn shadow_rows_maps_births_and_deaths_and_refuses_every_other_column() {
    let mut meso = row(4, 2, 1, 1);
    meso.tier = Tier::Meso;
    assert_eq!(
        shadow_rows(&[row(1, 0, 3, 2), meso]).unwrap(),
        [
            ShadowRow {
                tick: 1,
                tile: 0,
                tier: ShadowTier::Micro,
                asexual_births: 3,
                deaths: 2
            },
            ShadowRow {
                tick: 4,
                tile: 2,
                tier: ShadowTier::Meso,
                asexual_births: 1,
                deaths: 1
            },
        ]
    );
    assert_eq!(shadow_rows(&[]).unwrap(), []);
    let columns: [Column; 6] = [
        ("sexual_births", |c| c.sexual_births = 1),
        ("migrations_in", |c| c.migrations_in = 1),
        ("migrations_out", |c| c.migrations_out = 1),
        ("promotions_out", |c| c.promotions_out = 1),
        ("promotions_in", |c| c.promotions_in = 1),
        ("abiogenesis", |c| c.abiogenesis = 1),
    ];
    for (name, set) in columns {
        let mut bad = row(2, 0, 1, 0);
        set(&mut bad.counts);
        assert_eq!(
            shadow_rows(&[row(1, 0, 1, 0), bad]),
            Err(ShadowError::Unsupported(name))
        );
    }
}

#[test]
fn the_recorder_folds_deaths_and_births_of_a_row_in_either_order() {
    use driftline_core::BirthRecord;
    let birth = BirthRecord {
        tile: 1,
        parent: GenotypeId(0),
        parent_b: None,
        child: GenotypeId(0),
        born: None,
        founded: None,
    };
    let death = |tick, tile| DeathRecord {
        tick,
        tile,
        genotype: GenotypeId(0),
    };
    let mut recorder = TapeRecorder::new();
    recorder.observe_death(&death(1, 1));
    recorder.observe(1, &birth);
    recorder.observe(1, &birth);
    recorder.observe(2, &birth);
    recorder.observe_death(&death(2, 1));
    recorder.observe_death(&death(3, 0));
    let tape = recorder.finish().unwrap();
    assert_eq!(
        tape.rows(),
        [row(1, 1, 2, 1), row(2, 1, 1, 1), row(3, 0, 0, 1)]
    );
}

#[test]
fn the_shadow_tape_equals_hand_built_rows_with_deaths_only_and_with_both() {
    let deaths_only = [row(1, 0, 0, 5), row(2, 2, 0, 3), row(4, 2, 0, 7)];
    assert_eq!(shadow_tape(&deaths_only, 5), deaths_only);
    let both = [
        row(1, 0, 4, 5),
        row(1, 1, 2, 0),
        row(2, 2, 6, 3),
        row(4, 2, 1, 7),
        row(6, 0, 0, 2),
    ];
    assert_eq!(shadow_tape(&both, 6), both);
    assert_eq!(compare(&both, &shadow_tape(&both, 6)), Ok(()));
}

/// A live seeded run's tape, its final per-tile counts and its tick.
fn live(seed: u64, ticks: u64) -> (Vec<TapeRow>, Vec<u32>) {
    let mut world = common::world(seed);
    let mut recorder = TapeRecorder::new();
    world.step_observed(ticks, &mut |tick, r| recorder.observe(tick, r));
    let counts = world
        .state()
        .tiles
        .iter()
        .map(|t| t.organisms.len())
        .collect();
    (recorder.finish().expect("in order").rows().to_vec(), counts)
}

#[test]
fn a_shadow_of_a_live_run_has_the_live_tape_and_the_live_counts() {
    // `common::world` is built from `seed`, so the shadow must use the same shape.
    let (rows, counts) = live(SEED, 12);
    assert!(rows.len() > 3, "the run must have births");
    let mut recorder = TapeRecorder::new();
    let outcome = ShadowControl::run(
        SEED,
        &rules(),
        TILES,
        ORGANISMS,
        &shadow_rows(&rows).unwrap(),
        12,
        &mut recorder,
    )
    .unwrap();
    let shadow = recorder.finish().unwrap();
    assert_eq!(compare(&rows, shadow.rows()), Ok(()));
    assert_eq!(outcome.tile_counts, counts);
    assert_eq!(outcome.tick, 12);
}

#[test]
fn an_altered_row_is_reported_exactly() {
    let (mut rows, _) = live(SEED, 12);
    let shadow = shadow_tape(&rows, 12);
    let at = rows.len() / 2;
    rows[at].counts.deaths = 0;
    rows[at].counts.asexual_births += 1;
    let r = rows[at];
    assert_eq!(
        compare(&rows, &shadow),
        Err(TapeMismatch {
            tick: r.tick,
            tile: r.tile,
            tier: Tier::Micro,
            column: "asexual_births"
        })
    );
}

/// Feeds a tree from the shadow's sink, and a recorder alongside.
struct TreeSink<'a>(&'a mut GenotypeTree);

impl ShadowSink for TreeSink<'_> {
    fn birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
        self.0.on_birth(tick, record);
    }
    fn death(&mut self, record: DeathRecord) {
        self.0.on_release(record.tick, record.genotype);
    }
}

#[test]
fn a_tree_fed_the_shadow_with_keep_abundance_one_never_panics_and_matches_the_run() {
    let world = common::world(SEED);
    let config = TelemetryConfig {
        keep_abundance: 1,
        ..TelemetryConfig::default()
    };
    let mut tree = GenotypeTree::from_table(&world.state().genotypes, 0, config, |_| 0);
    // Heavy turnover with births of mutated genomes: extinct genotypes can be born again.
    let rows: Vec<ShadowRow> = (1..=40)
        .flat_map(|tick| {
            (0..TILES).map(move |tile| ShadowRow {
                tick,
                tile,
                tier: ShadowTier::Micro,
                asexual_births: 12,
                deaths: 12,
            })
        })
        .collect();
    let outcome = ShadowControl::run(
        SEED,
        &rules(),
        TILES,
        ORGANISMS,
        &rows,
        40,
        &mut TreeSink(&mut tree),
    )
    .unwrap();
    let alive = tree.nodes().filter(|(_, n)| n.live_count > 0).count();
    assert_eq!(alive, usize::try_from(outcome.live_genotypes).unwrap());
    assert!(tree.nodes().count() >= alive);
    assert!(
        tree.summaries().is_empty(),
        "with keep_abundance = 1 nothing is folded away"
    );
}

#[test]
fn a_released_genotype_born_again_revives_its_node_with_genome_and_species() {
    let g = common::genome(0);
    let mut table = GenotypeTable::new();
    table.intern(g.clone(), rules().speciation.tau());
    let config = TelemetryConfig {
        keep_abundance: 1,
        ..TelemetryConfig::default()
    };
    let mut tree = GenotypeTree::from_table(&table, 0, config, |_| 0);
    let species = tree.node(GenotypeId(0)).unwrap().species;
    tree.on_release(1, GenotypeId(0));
    assert_eq!(tree.node(GenotypeId(0)).unwrap().live_count, 0);
    // The core table keeps the extinct genotype and reports it again when it comes back.
    tree.on_birth(
        2,
        &BirthRecord {
            tile: 0,
            parent: GenotypeId(0),
            parent_b: None,
            child: GenotypeId(0),
            born: Some(NewGenotype {
                hash: &g.hash(),
                genome: &g,
                species: SpeciesId(species),
            }),
            founded: None,
        },
    );
    let node = tree.node(GenotypeId(0)).unwrap();
    assert_eq!((node.live_count, node.species), (1, species));
    assert_eq!(tree.genome(GenotypeId(0)), Some(&g));
}
