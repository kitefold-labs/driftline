//! The telemetry host: what the tick thread hands over arrives intact, loss is reported
//! and never stalls a tick, and the thread answers genome and store requests.

use std::time::{Duration, Instant};

use driftline_core::rules::Rules;
use driftline_core::{GenotypeId, World};
use driftline_telemetry::{
    Counts, QueryLimits, TapeRecorder, TapeRow, Telemetry, TelemetryConfig, Tier,
};

use super::*;

/// Tiles and founders per tile of the worlds built here and in the `serve` tests.
pub(crate) const SHAPE: (u16, u32) = (3, 60);

/// Rules with room to divide and mutation rates high enough that genomes change.
const RULES: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n\
     [speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n";

pub(crate) fn rules() -> Rules {
    RULES.parse().expect("valid rules")
}

pub(crate) fn world(seed: u64) -> World {
    World::new(seed, &rules(), SHAPE.0, SHAPE.1).expect("founders fit")
}

fn settings() -> Settings {
    Settings {
        publish_interval: 1,
        store_interval_ticks: 1_000,
        config: TelemetryConfig {
            census_interval: 2,
            ..TelemetryConfig::default()
        },
        ..Settings::default()
    }
}

fn host(seed: u64, settings: Settings) -> (World, Feed, Handle) {
    let world = world(seed);
    let seeded = Telemetry::new(&world, settings.config.clone());
    let (feed, handle) = start(seeded, (0, world.hash()), settings).expect("thread");
    (world, feed, handle)
}

/// Waits until the published tape covers `tick`.
async fn covered(handle: &Handle, tick: u64) -> Arc<TapeSnapshot> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(snapshot) = handle.tape()
            && snapshot.tick >= tick
        {
            return snapshot;
        }
        assert!(Instant::now() < end, "tick {tick} was never published");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn row(tick: u64, tile: u16, births: u32) -> TapeRow {
    TapeRow {
        tick,
        tile,
        tier: Tier::Micro,
        counts: Counts {
            asexual_births: births,
            ..Counts::default()
        },
    }
}

fn batch(tick: u64, rows: Vec<TapeRow>) -> Batch {
    Batch {
        tick,
        hash: [7; 32],
        rows,
        births: Vec::new(),
        census: None,
    }
}

#[tokio::test]
async fn the_snapshot_tape_equals_a_run_tape_at_the_same_tick_and_seed() {
    let (mut live, feed, handle) = host(7, settings());
    for _ in 0..12 {
        feed.tick(&mut live);
    }
    let snapshot = covered(&handle, 12).await;

    let mut reference = world(7);
    let mut recorder = TapeRecorder::new();
    reference.step_observed(12, &mut |tick, r| recorder.observe(tick, r));
    let expected = recorder.finish().unwrap();
    assert!(expected.rows().len() > 3, "the run must have births");
    assert_eq!(snapshot.rows, expected.rows());
    assert_eq!(snapshot.tick, 12);
    assert_eq!(snapshot.hash, live.hash());
    // The last tile with births of each tick has its row: every tick's rows are present.
    for tick in 1..=12 {
        let last = expected.rows().iter().rfind(|r| r.tick == tick);
        assert_eq!(snapshot.rows.iter().rfind(|r| r.tick == tick), last);
    }
}

#[tokio::test]
async fn a_tick_without_births_adds_no_row_and_still_advances_the_snapshot() {
    let (_, feed, handle) = host(7, settings());
    feed.send(batch(1, vec![row(1, 0, 2)]));
    feed.send(batch(2, Vec::new()));
    let snapshot = covered(&handle, 2).await;
    assert_eq!(snapshot.rows, [row(1, 0, 2)]);
    assert_eq!(snapshot.tick, 2);
    assert!(!feed.lost());
}

#[tokio::test]
async fn rows_the_tape_cannot_take_lose_telemetry_and_readers_get_unavailable() {
    let (_, feed, handle) = host(7, settings());
    feed.send(batch(3, vec![row(3, 0, 1)]));
    covered(&handle, 3).await;
    // Rows for a tick already on the tape are an out-of-order append.
    feed.send(batch(4, vec![row(3, 0, 1)]));
    let end = Instant::now() + Duration::from_secs(20);
    while handle.tape().is_ok() {
        assert!(Instant::now() < end, "the loss was never reported");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(handle.genome([0; 32]).await.is_err());
    assert!(handle.store().await.is_err());
    // The tick thread learns of it and stops sending.
    assert!(feed.lost());
}

#[test]
fn a_stalled_consumer_loses_telemetry_but_ticks_keep_advancing() {
    let (feed, _stalled, lost) = pipe(1, TelemetryConfig::default());
    let mut live = world(7);
    for _ in 0..5 {
        feed.tick(&mut live);
    }
    assert_eq!(live.state().tick, 5, "ticks do not wait for telemetry");
    assert!(feed.lost() && lost.load(Ordering::SeqCst));
    // Once lost, a tick still runs and still reports its hash.
    let hash = feed.tick(&mut live);
    assert_eq!((live.state().tick, hash), (6, live.hash()));
}

#[test]
fn a_stopped_telemetry_thread_loses_telemetry() {
    let (feed, receiver, _) = pipe(4, TelemetryConfig::default());
    drop(receiver);
    feed.send(batch(1, Vec::new()));
    assert!(feed.lost());
}

#[tokio::test]
async fn a_genome_is_found_by_hash_for_founders_and_for_genotypes_born_in_the_run() {
    let (mut live, feed, handle) = host(7, settings());
    for _ in 0..8 {
        feed.tick(&mut live);
    }
    covered(&handle, 8).await;
    let table = &live.state().genotypes;
    assert!(table.len() > 4, "the run must create genotypes");
    for (id, genotype) in table.iter() {
        let found = handle.genome(genotype.hash).await.expect("telemetry is up");
        assert_eq!(found.as_ref(), Some(&genotype.genome), "{id:?}");
    }
    assert_eq!(handle.genome([9; 32]).await, Ok(None));
}

#[tokio::test]
async fn the_served_tree_matches_the_genotype_table_and_the_census_is_kept() {
    let (mut live, feed, handle) = host(7, settings());
    for _ in 0..8 {
        feed.tick(&mut live);
    }
    covered(&handle, 8).await;
    let store = handle.store().await.unwrap().unwrap();
    let result = store
        .lock()
        .unwrap()
        .query("SELECT genotype, live_count FROM genotypes ORDER BY genotype")
        .unwrap();
    let expected: Vec<Vec<String>> = live
        .state()
        .genotypes
        .iter()
        .map(|(GenotypeId(id), g)| vec![id.to_string(), g.live_count.to_string()])
        .collect();
    assert_eq!(result.rows, expected);
    let census = store
        .lock()
        .unwrap()
        .query("SELECT count(*) FROM census")
        .unwrap();
    assert_ne!(census.rows[0][0], "0");
}

#[tokio::test]
async fn the_store_is_reused_until_it_is_older_than_the_interval() {
    let reused = Settings {
        store_interval_ticks: 1_000,
        ..settings()
    };
    let (mut live, feed, handle) = host(7, reused);
    feed.tick(&mut live);
    covered(&handle, 1).await;
    let first = handle.store().await.unwrap().unwrap();
    assert!(Arc::ptr_eq(&first, &handle.store().await.unwrap().unwrap()));

    let always = Settings {
        store_interval_ticks: 0,
        ..settings()
    };
    let (mut live, feed, handle) = host(7, always);
    feed.tick(&mut live);
    covered(&handle, 1).await;
    let first = handle.store().await.unwrap().unwrap();
    assert!(!Arc::ptr_eq(
        &first,
        &handle.store().await.unwrap().unwrap()
    ));
}

#[tokio::test]
async fn requests_after_the_thread_stopped_are_unavailable() {
    let (feed, handle) = {
        let (_, feed, handle) = host(7, settings());
        (feed, handle)
    };
    drop(feed);
    let end = Instant::now() + Duration::from_secs(20);
    // The thread ends once the feed is gone; until then a request is still answered.
    while handle.genome([0; 32]).await.is_ok() {
        assert!(Instant::now() < end, "the thread never stopped");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(handle.store().await.is_err());
}

#[tokio::test]
async fn a_failing_store_build_is_reported_not_swallowed() {
    let broken = Settings {
        limits: QueryLimits {
            memory_limit: "not a size".into(),
            ..QueryLimits::default()
        },
        ..settings()
    };
    let (_, _feed, handle) = host(7, broken);
    let error = handle.store().await.unwrap().unwrap_err();
    assert!(error.contains("telemetry store"), "{error}");
}
