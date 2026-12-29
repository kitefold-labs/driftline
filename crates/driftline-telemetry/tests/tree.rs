//! The genotype tree: seeding, births, extinction and folding.

mod common;

use common::genome;
use driftline_core::{BirthRecord, Fx, GenotypeId, GenotypeTable, NewGenotype, SpeciesId};
use driftline_telemetry::{GenotypeTree, SimEvent, TelemetryConfig};

fn config(keep_abundance: u32, keep_ticks: u64) -> TelemetryConfig {
    TelemetryConfig {
        keep_abundance,
        keep_ticks,
        ..TelemetryConfig::default()
    }
}

/// A tree with one founder (id 0, `live` organisms).
fn seeded(live: u32, config: TelemetryConfig) -> GenotypeTree {
    let mut table = GenotypeTable::new();
    for _ in 0..live {
        table.intern(genome(0), Fx::from_raw(1 << 14));
    }
    GenotypeTree::from_table(&table, 0, config, |_| 2)
}

/// A birth of `child`, with genome `genome(child)`, from `parent` when nothing alive has it.
fn born(tree: &mut GenotypeTree, tick: u64, parent: u32, child: u32) {
    let g = genome(u64::from(child));
    let hash = g.hash();
    tree.on_birth(
        tick,
        &BirthRecord {
            tile: 1,
            parent: GenotypeId(parent),
            parent_b: None,
            child: GenotypeId(child),
            born: Some(NewGenotype {
                hash: &hash,
                genome: &g,
                species: SpeciesId(0),
            }),
            founded: None,
        },
    );
}

/// A birth of an existing genotype: the child's genome equals its parent's.
fn copy(tree: &mut GenotypeTree, tick: u64, id: u32) {
    tree.on_birth(
        tick,
        &BirthRecord {
            tile: 0,
            parent: GenotypeId(id),
            parent_b: None,
            child: GenotypeId(id),
            born: None,
            founded: None,
        },
    );
}

fn extinct(events: &[SimEvent]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|e| match e {
            SimEvent::GenotypeExtinct { genotype, .. } => Some(genotype.0),
            _ => None,
        })
        .collect()
}

#[test]
fn founders_are_roots_with_their_hash_and_genome() {
    let tree = seeded(3, config(0, 0));
    let node = tree.node(GenotypeId(0)).expect("founder");
    assert_eq!(
        (node.live_count, node.peak_abundance, node.parent_a),
        (3, 3, None)
    );
    assert_eq!(node.origin_tile, 2, "the tile comes from the caller");
    assert_eq!(tree.genome(GenotypeId(0)), Some(&genome(0)));
    assert_eq!(tree.genome_by_hash(&genome(0).hash()), Some(&genome(0)));
    assert_eq!(tree.hash(GenotypeId(0)), Some(&genome(0).hash()));
    assert_eq!(
        tree.events(),
        [
            SimEvent::GenotypeCreated {
                tick: 0,
                tile: 2,
                genotype: GenotypeId(0),
                hash: genome(0).hash(),
                parent_a: None,
                parent_b: None,
                species: 0,
            },
            SimEvent::SpeciesFounded {
                tick: 0,
                species: 0,
                parent_species: None,
                founder: GenotypeId(0),
            }
        ]
    );
}

#[test]
fn seeding_at_a_later_tick_skips_extinct_entries_and_starts_the_living_there() {
    let mut table = GenotypeTable::new();
    let dead = table.intern(genome(0), Fx::from_raw(1 << 14));
    let live = table.intern(genome(1), Fx::from_raw(1 << 14));
    table.release(dead);
    let mut tree = GenotypeTree::from_table(&table, 500, config(0, 10), |_| 2);
    assert_eq!(tree.nodes().map(|(id, _)| id).collect::<Vec<_>>(), [live]);
    assert_eq!(
        tree.events(),
        [
            SimEvent::GenotypeCreated {
                tick: 500,
                tile: 2,
                genotype: live,
                hash: genome(1).hash(),
                parent_a: None,
                parent_b: None,
                species: 1,
            },
            SimEvent::SpeciesFounded {
                tick: 500,
                species: 0,
                parent_species: None,
                founder: dead,
            },
            SimEvent::SpeciesFounded {
                tick: 500,
                species: 1,
                parent_species: None,
                founder: live,
            }
        ]
    );
    let node = tree.node(live).expect("living");
    assert_eq!((node.origin_tick, node.last_seen), (500, 500));

    // The extinct genotype comes back as an ordinary child of its new parent.
    born(&mut tree, 501, live.0, dead.0);
    let node = tree.node(dead).expect("back");
    assert_eq!((node.parent_a, node.origin_tick), (Some(live), 501));

    // 5 ticks in the tree is below keep_ticks: the 500 before it do not count.
    tree.on_release(505, dead);
    tree.on_release(505, live);
    assert!(tree.nodes().next().is_none(), "everything folds");
}

#[test]
fn a_new_genotype_becomes_a_child_node_and_an_unchanged_birth_only_counts() {
    let mut tree = seeded(1, config(0, 0));
    born(&mut tree, 5, 0, 1);
    copy(&mut tree, 6, 1);
    let child = tree.node(GenotypeId(1)).expect("child");
    assert_eq!((child.live_count, child.peak_abundance), (2, 2));
    assert_eq!(
        (child.parent_a, child.origin_tick, child.origin_tile),
        (Some(GenotypeId(0)), 5, 1)
    );
    assert_eq!(child.last_seen, 6);
    assert_eq!(tree.genome(GenotypeId(1)), Some(&genome(1)));
    assert_eq!(tree.genome_by_hash(&genome(1).hash()), Some(&genome(1)));
    let created = tree
        .events()
        .iter()
        .filter(|e| matches!(e, SimEvent::GenotypeCreated { .. }))
        .count();
    assert_eq!(created, 2, "the unchanged birth emits nothing");
    assert!(matches!(
        tree.events()[2],
        SimEvent::GenotypeCreated {
            tick: 5,
            tile: 1,
            parent_a: Some(GenotypeId(0)),
            ..
        }
    ));
}

#[test]
fn an_extinct_leaf_is_folded_and_its_genome_dropped() {
    let mut tree = seeded(1, config(0, 0));
    born(&mut tree, 5, 0, 1);
    tree.on_release(9, GenotypeId(1));
    assert!(tree.node(GenotypeId(1)).is_none());
    assert_eq!(tree.genome(GenotypeId(1)), None);
    assert_eq!(tree.genome_by_hash(&genome(1).hash()), None);
    assert_eq!(extinct(tree.events()), [1]);
    assert_eq!(
        tree.events().last(),
        Some(&SimEvent::GenotypeExtinct {
            tick: 9,
            genotype: GenotypeId(1)
        })
    );
    let [s] = tree.summaries() else {
        panic!("one summary")
    };
    assert_eq!(
        (s.clade_root, s.genotypes, s.peak_abundance),
        (GenotypeId(1), 1, 1)
    );
    assert_eq!((s.first_tick, s.last_tick), (5, 9));
    assert!(
        tree.node(GenotypeId(0)).is_some(),
        "the living parent stays"
    );
}

#[test]
fn an_extinct_ancestor_of_a_living_node_is_kept_until_its_last_descendant_folds() {
    let mut tree = seeded(1, config(0, 0));
    born(&mut tree, 2, 0, 1);
    born(&mut tree, 4, 1, 2);
    tree.on_release(6, GenotypeId(0));
    tree.on_release(7, GenotypeId(1));
    assert!(tree.node(GenotypeId(0)).is_some() && tree.node(GenotypeId(1)).is_some());
    assert_eq!(tree.summaries(), []);
    tree.on_release(8, GenotypeId(2));
    assert!(tree.nodes().next().is_none(), "the whole lineage folded");
    let [s] = tree.summaries() else {
        panic!("one clade, one summary")
    };
    assert_eq!((s.clade_root, s.genotypes), (GenotypeId(0), 3));
    assert_eq!((s.first_tick, s.last_tick), (0, 8));
    assert_eq!(extinct(tree.events()), [0, 1, 2]);
}

#[test]
fn a_clade_stops_folding_below_a_living_ancestor() {
    let mut tree = seeded(1, config(0, 0));
    born(&mut tree, 2, 0, 1);
    born(&mut tree, 3, 1, 2);
    born(&mut tree, 3, 1, 3);
    tree.on_release(5, GenotypeId(1));
    tree.on_release(6, GenotypeId(2));
    tree.on_release(7, GenotypeId(3));
    let roots: Vec<_> = tree
        .summaries()
        .iter()
        .map(|s| (s.clade_root.0, s.genotypes))
        .collect();
    assert_eq!(
        roots,
        [(2, 1), (1, 2)],
        "the second leaf takes its parent with it"
    );
    assert_eq!(tree.nodes().map(|(id, _)| id.0).collect::<Vec<_>>(), [0]);
}

#[test]
fn a_genotype_that_returns_after_it_was_folded_is_a_new_node() {
    let mut tree = seeded(1, config(0, 0));
    born(&mut tree, 5, 0, 1);
    tree.on_release(9, GenotypeId(1));
    assert!(tree.node(GenotypeId(1)).is_none(), "folded");
    born(&mut tree, 12, 0, 1);
    let node = tree.node(GenotypeId(1)).expect("back in the tree");
    assert_eq!((node.live_count, node.origin_tick), (1, 12));
    assert_eq!(tree.genome_by_hash(&genome(1).hash()), Some(&genome(1)));
    tree.on_release(15, GenotypeId(1));
    tree.on_release(16, GenotypeId(0));
    assert!(tree.nodes().next().is_none(), "everything folds again");
    assert_eq!(extinct(tree.events()), [1, 1, 0]);
}

#[test]
fn a_genotype_that_returns_while_its_extinct_node_is_kept_reuses_the_node() {
    let mut tree = seeded(1, config(0, 0));
    born(&mut tree, 2, 0, 1);
    born(&mut tree, 4, 1, 2);
    tree.on_release(5, GenotypeId(1));
    // 2 is alive, so 1 is still in the tree when 2 mutates back to it.
    born(&mut tree, 6, 2, 1);
    let node = tree.node(GenotypeId(1)).expect("kept");
    assert_eq!(
        (node.live_count, node.origin_tick, node.parent_a),
        (1, 2, Some(GenotypeId(0)))
    );
    let created = tree
        .events()
        .iter()
        .filter(|e| matches!(e, SimEvent::GenotypeCreated { .. }))
        .count();
    assert_eq!(created, 3, "the return creates nothing");
    for id in [2, 1, 0] {
        tree.on_release(8, GenotypeId(id));
    }
    assert!(
        tree.nodes().next().is_none(),
        "no child was counted twice, so everything folds"
    );
}

#[test]
fn a_high_peak_or_a_long_life_keeps_an_extinct_node() {
    let mut tree = seeded(1, config(2, 0));
    born(&mut tree, 5, 0, 1);
    copy(&mut tree, 5, 1);
    tree.on_release(6, GenotypeId(1));
    tree.on_release(7, GenotypeId(1));
    assert!(
        tree.node(GenotypeId(1)).is_some(),
        "peak 2 meets keep_abundance 2"
    );
    assert_eq!(tree.summaries(), []);

    let mut tree = seeded(1, config(0, 10));
    born(&mut tree, 5, 0, 1);
    born(&mut tree, 5, 0, 2);
    tree.on_release(14, GenotypeId(1));
    tree.on_release(15, GenotypeId(2));
    assert!(
        tree.node(GenotypeId(1)).is_none(),
        "9 ticks is below keep_ticks"
    );
    assert!(
        tree.node(GenotypeId(2)).is_some(),
        "10 ticks meets keep_ticks"
    );
}

#[test]
fn every_event_variant_is_logged_in_emit_order() {
    let mut tree = seeded(1, config(0, 0));
    let events = [
        SimEvent::SpeciesFounded {
            tick: 1,
            species: 1,
            parent_species: Some(0),
            founder: GenotypeId(0),
        },
        SimEvent::Abiogenesis {
            tick: 2,
            tile: 1,
            genotype: GenotypeId(0),
        },
        SimEvent::Perturbation {
            tick: 3,
            kind: 1,
            tile: 1,
        },
        SimEvent::EpochTransition {
            tick: 4,
            epoch_id: 2,
        },
    ];
    for e in &events {
        tree.record(e.clone());
    }
    // The founder's creation and its species' founding come first.
    assert_eq!(&tree.events()[2..], events);
}

#[test]
#[should_panic(expected = "live count 0")]
fn releasing_a_genotype_with_no_organisms_panics() {
    let mut tree = seeded(1, config(1, 0));
    tree.on_release(1, GenotypeId(0));
    tree.on_release(2, GenotypeId(0));
}

#[test]
fn the_counters_track_nodes_created_retained_and_folded() {
    let mut tree = seeded(1, config(0, 0));
    assert_eq!((tree.created(), tree.retained(), tree.pruned()), (1, 1, 0));
    born(&mut tree, 2, 0, 1);
    born(&mut tree, 4, 1, 2);
    copy(&mut tree, 5, 2);
    assert_eq!((tree.created(), tree.retained(), tree.pruned()), (3, 3, 0));
    // Genotype 2 holds two organisms; folding 1 and 2 needs both released, then 1 is
    // childless and extinct too, so the whole clade folds into one summary of 2.
    tree.on_release(6, GenotypeId(1));
    tree.on_release(7, GenotypeId(2));
    assert_eq!((tree.created(), tree.retained(), tree.pruned()), (3, 3, 0));
    tree.on_release(8, GenotypeId(2));
    assert_eq!((tree.created(), tree.retained(), tree.pruned()), (3, 1, 2));
}
