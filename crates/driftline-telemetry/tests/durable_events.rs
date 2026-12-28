//! A durable run and its replay produce the perturbation and epoch events.

mod common;

use driftline_core::micro::Element;
use driftline_core::replay::{Limits, ReplayInput, replay};
use driftline_core::{AppliedPerturbation, EpochStart, Observer, Perturbation};
use driftline_durability::store::Store;
use driftline_durability::{Config, Durable, Request, Shape};
use driftline_telemetry::{QueryLimits, SimEvent, Telemetry, TelemetryConfig, TelemetryStore};

/// Collects what an observer is told as simulation events, in order.
#[derive(Default)]
struct Collect(Vec<SimEvent>);

impl Observer for Collect {
    fn perturbation(&mut self, applied: AppliedPerturbation, _: &Perturbation) {
        self.0.push(applied.into());
    }
    fn epoch(&mut self, start: EpochStart) {
        self.0.push(start.into());
    }
}

const SHAPE: Shape = Shape {
    seed: 7,
    tiles: 3,
    organisms: 60,
};

fn rules(tau: i64) -> String {
    common::RULES.replace("tau_speciation = 16384", &format!("tau_speciation = {tau}"))
}

/// One perturbation at tick 3 and a rules change queued at tick 2, applied at tick 4.
fn live(dir: &std::path::Path) -> (Vec<SimEvent>, Durable) {
    let cfg = Config {
        macro_tick: 2,
        checkpoint_every: 100,
        ..Config::new("sha")
    };
    let mut events = Collect::default();
    let mut d =
        Durable::create(dir, rules(16_384).as_bytes(), SHAPE, cfg, &mut events).expect("creates");
    d.submit(Request {
        apply_tick: 3,
        kind: 1,
        tile: 2,
        x: 5,
        y: 6,
        element: Element::Nitrogen,
        amount: 1000,
    })
    .expect("submits");
    d.run(2, &mut events).expect("runs");
    d.queue_rules(rules(1).into_bytes()).expect("queues");
    d.run(4, &mut events).expect("runs");
    (events.0, d)
}

#[test]
fn a_durable_run_emits_the_epoch_and_perturbation_events_in_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (events, _) = live(dir.path());
    assert_eq!(
        events,
        [
            SimEvent::EpochTransition {
                tick: 0,
                epoch_id: 0
            },
            SimEvent::Perturbation {
                tick: 3,
                kind: 1,
                tile: 2
            },
            SimEvent::EpochTransition {
                tick: 4,
                epoch_id: 1
            },
        ]
    );
}

#[test]
fn the_events_load_into_the_events_table() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (events, d) = live(dir.path());
    let mut telemetry = Telemetry::new(d.world(), TelemetryConfig::default());
    for event in events {
        telemetry.tree_mut().record(event);
    }
    let store = TelemetryStore::build(&telemetry, QueryLimits::default()).expect("builds");
    let found = store
        .query(
            "SELECT event, tick, tile, perturbation_kind, epoch_id FROM events \
             WHERE event IN ('Perturbation', 'EpochTransition') ORDER BY seq",
        )
        .expect("queries");
    assert_eq!(
        found.rows,
        [
            ["EpochTransition", "0", "NULL", "NULL", "0"],
            ["Perturbation", "3", "2", "1", "NULL"],
            ["EpochTransition", "4", "NULL", "NULL", "1"],
        ]
    );
}

#[test]
fn replaying_each_epoch_yields_the_same_events_as_the_live_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (live_events, d) = live(dir.path());
    let store = Store::new(dir.path());
    let chain = driftline_durability::log::scan(&store.chain_path()).expect("reads");
    let wal = driftline_durability::Wal::open(&store.wal_path())
        .expect("opens")
        .1;
    let limits = Limits {
        max_bytes: 1 << 30,
        max_tiles: 16,
        capacity: 400,
    };
    // Rebuild the epochs and their records from the log, as recovery does.
    let mut epochs: Vec<(driftline_core::Epoch, Vec<driftline_core::HashRecord>)> = Vec::new();
    for payload in &chain.records {
        let mut r = driftline_core::canon::Reader::new(&payload[1..]);
        if payload[0] == 0 {
            epochs.push((
                driftline_core::Epoch::decode(&mut r).expect("epoch"),
                Vec::new(),
            ));
        } else {
            epochs
                .last_mut()
                .expect("an epoch first")
                .1
                .push(driftline_core::HashRecord::decode(&mut r).expect("hash"));
        }
    }
    assert_eq!(epochs.len(), 2);
    let mut replayed = Vec::new();
    for (epoch, records) in &epochs {
        let rules = store
            .read_rules(&epoch.rules_toml_hash)
            .expect("reads")
            .expect("stored");
        // Epoch 0 from its start checkpoint; epoch 1 from the checkpoint at its start.
        let checkpoint = store.read_checkpoint(epoch.start_tick).expect("checkpoint");
        let mut seen = Collect::default();
        replay(
            &ReplayInput {
                checkpoint: &checkpoint,
                epoch,
                rules: &rules,
                wal: &wal,
                chain: records,
                to_tick: u64::MAX,
                limits,
            },
            &mut seen,
        )
        .expect("replays");
        replayed.extend(seen.0);
    }
    assert_eq!(replayed, live_events);
    assert_eq!(d.epoch().epoch_id, 1);
}
