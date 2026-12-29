//! Species in telemetry: `SpeciesFounded` from a real run, species taken from the birth
//! record, and a fold on another thread that has no table access.

mod common;

use driftline_core::{BirthRecord, Genome, GenotypeId, NewGenotype, SpeciesId, World};
use driftline_telemetry::{GenotypeTree, SimEvent, Telemetry, TelemetryConfig};
use std::collections::BTreeMap;
use std::sync::mpsc;

fn founded(events: &[SimEvent]) -> Vec<(u64, u32, GenotypeId)> {
    events
        .iter()
        .filter_map(|e| match e {
            SimEvent::SpeciesFounded {
                tick,
                species,
                founder,
                ..
            } => Some((*tick, *species, *founder)),
            _ => None,
        })
        .collect()
}

fn run(seed: u64, tau: i64, ticks: u64) -> (World, Telemetry) {
    let mut world = common::world_with_tau(seed, tau);
    let mut telemetry = Telemetry::new(&world, TelemetryConfig::default());
    telemetry.run(&mut world, ticks);
    (world, telemetry)
}

#[test]
fn a_tiny_tau_emits_one_event_per_species_in_the_table() {
    let (world, telemetry) = run(7, 0, 8);
    let table = &world.state().genotypes;
    let events = founded(telemetry.tree().events());
    // A threshold of 0 makes every new genotype its own species.
    assert!(table.species_count() > table.len() / 2);
    assert_eq!(
        events.len(),
        usize::try_from(table.species_count()).unwrap()
    );
    for (i, (tick, species, founder)) in events.iter().enumerate() {
        assert_eq!(
            usize::try_from(*species).unwrap(),
            i,
            "ids in founding order"
        );
        assert_eq!(
            table.representative(SpeciesId(*species)),
            Some(*founder),
            "the founder is the representative"
        );
        assert_eq!(*tick == 0, founder.0 < 4, "tick 0 is the seeded founders");
    }
    assert!(events.windows(2).all(|w| w[0].0 <= w[1].0));
}

#[test]
fn species_in_the_tree_and_events_match_the_core_table() {
    for tau in [0, 16_384, 131_072] {
        let (world, telemetry) = run(5, tau, 8);
        let table = &world.state().genotypes;
        for (id, node) in telemetry.tree().nodes() {
            assert_eq!(node.species, table.get(id).unwrap().species.0, "{id:?}");
        }
        let events = telemetry.tree().events();
        assert_eq!(
            founded(events).len(),
            usize::try_from(table.species_count()).unwrap(),
            "tau {tau}"
        );
        // Both events carry the species of the table; a founding names its parent's too.
        for e in events {
            if let SimEvent::SpeciesFounded {
                parent_species,
                founder,
                ..
            } = e
            {
                let parent = telemetry.tree().node(*founder).unwrap().parent_a;
                let want = parent.map(|p| table.get(p).unwrap().species.0);
                assert_eq!(*parent_species, want, "{founder:?}");
            }
            if let SimEvent::GenotypeCreated {
                genotype, species, ..
            } = e
            {
                assert_eq!(*species, table.get(*genotype).unwrap().species.0);
            }
        }
    }
}

/// A birth record with its borrows copied, as a telemetry thread would receive it.
struct Owned {
    tick: u64,
    tile: u16,
    parent: GenotypeId,
    child: GenotypeId,
    born: Option<([u8; 32], Genome, SpeciesId)>,
    founded: Option<SpeciesId>,
}

fn fold(tree: &mut GenotypeTree, b: &Owned) {
    let born = b.born.as_ref().map(|(hash, genome, species)| NewGenotype {
        hash,
        genome,
        species: *species,
    });
    tree.on_birth(
        b.tick,
        &BirthRecord {
            tile: b.tile,
            parent: b.parent,
            parent_b: None,
            child: b.child,
            born,
            founded: b.founded,
        },
    );
}

fn seed_tree(world: &World) -> GenotypeTree {
    GenotypeTree::from_table(
        &world.state().genotypes,
        world.state().tick,
        TelemetryConfig::default(),
        |_| 0,
    )
}

fn summary(tree: &GenotypeTree) -> (Vec<SimEvent>, BTreeMap<u32, (u32, u32)>) {
    let nodes = tree
        .nodes()
        .map(|(id, n)| (id.0, (n.species, n.live_count)))
        .collect();
    (tree.events().to_vec(), nodes)
}

#[test]
fn a_fold_on_another_thread_gives_the_same_tree_and_events_without_the_table() {
    let mut world = common::world_with_tau(3, 0);
    let mut inline = seed_tree(&world);
    // Founders are seeded before any birth is handed over, so the thread gets a ready tree.
    let threaded = seed_tree(&world);
    let (tx, rx) = mpsc::channel::<Owned>();
    let handle = std::thread::spawn(move || {
        let mut tree = threaded;
        for b in rx {
            fold(&mut tree, &b);
        }
        tree
    });
    world.step_observed(8, &mut |tick, r| {
        let owned = Owned {
            tick,
            tile: r.tile,
            parent: r.parent,
            child: r.child,
            born: r.born.map(|b| (*b.hash, b.genome.clone(), b.species)),
            founded: r.founded,
        };
        fold(&mut inline, &owned);
        tx.send(owned).unwrap();
    });
    drop(tx);
    let threaded = handle.join().unwrap();
    assert!(
        founded(inline.events()).len() > 4,
        "the run must found species"
    );
    assert_eq!(summary(&threaded), summary(&inline));
}

#[test]
fn a_table_with_no_species_beyond_the_founders_emits_only_tick_zero_events() {
    // A huge tau keeps every mutant in its founder's species or the first one it fits.
    let (world, telemetry) = run(9, 131_072, 8);
    let events = founded(telemetry.tree().events());
    assert_eq!(events.len(), 1);
    assert_eq!(world.state().genotypes.species_count(), 1);
    assert_eq!(events[0].0, 0);
}
