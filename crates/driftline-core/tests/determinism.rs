//! The checksum must match the constant below on every platform. CI runs it
//! natively and, through `ci/check-wasm-checksum.mjs`, under wasm32.

#[path = "common/harness.rs"]
mod harness;

/// Update only for an intended change to arithmetic semantics. `ci/check-wasm-checksum.mjs`
/// reads this constant from here, so nothing in `ci/` needs changing with it.
pub const EXPECTED_CHECKSUM: u64 = 13_200_414_055_074_564_235;

#[test]
fn checksum_matches_committed_value() {
    assert_eq!(harness::checksum(), EXPECTED_CHECKSUM);
}

/// Query results of one fixed tile. Update only for an intended change to storage order,
/// grid layout or query order. wasm32 is covered through `EXPECTED_CHECKSUM`, which folds
/// the same tiles.
const EXPECTED_GRID_TILE_0: u64 = 1_687_890_747_833_265_527;

#[test]
fn grid_queries_match_committed_value() {
    assert_eq!(harness::grid_tile(0), EXPECTED_GRID_TILE_0);
}

/// Tiles share no state, so which thread builds a tile, and how many run at once, cannot
/// change its query results.
///
/// Each `grid_tile` builds its own state, so this holds by construction: it is a tripwire
/// for global mutable state, not evidence of cross-platform identity. That comes from
/// `EXPECTED_CHECKSUM`, which CI checks on `x86_64`, ARM64 and wasm32.
#[test]
fn grid_queries_do_not_depend_on_thread_count() {
    let serial: Vec<u64> = (0..harness::GRID_TILES).map(harness::grid_tile).collect();
    for threads in [1, 2, 8] {
        // Thread `t` builds tiles t, t + threads, t + 2 * threads, ...
        let per_thread: Vec<Vec<(u64, u64)>> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|t| {
                    scope.spawn(move || {
                        (0..harness::GRID_TILES)
                            .filter(|tile| tile % threads == t)
                            .map(|tile| (tile, harness::grid_tile(tile)))
                            .collect()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().expect("worker panicked"))
                .collect()
        });
        let mut parallel: Vec<(u64, u64)> = per_thread.into_iter().flatten().collect();
        parallel.sort_unstable();
        let expected: Vec<(u64, u64)> = (0..).zip(serial.iter().copied()).collect();
        assert_eq!(parallel, expected, "{threads} threads");
    }
}

/// Whole ticks with division and mutation give the same organisms, entity ids and genotype
/// ids however many threads step the tiles: ids are assigned in the serial commit, in tile
/// order, and each tile's tick writes only to that tile.
///
/// Like the grid test above, this is a tripwire for shared mutable state and for an id
/// that depends on scheduling. `EXPECTED_CHECKSUM` folds the same run, stepped serially.
#[test]
fn division_does_not_depend_on_thread_count() {
    let serial = harness::division_run(|tiles, ctx| {
        for tile in tiles {
            driftline_core::tick(tile, ctx);
        }
    });
    for threads in [1, 2, 8] {
        let parallel = harness::division_run(|tiles, ctx| {
            let per_thread = tiles.len().div_ceil(threads);
            std::thread::scope(|scope| {
                // Spawned last tile first, so no thread order matches tile order.
                for chunk in tiles.chunks_mut(per_thread).rev() {
                    scope.spawn(move || {
                        for tile in chunk.iter_mut().rev() {
                            driftline_core::tick(tile, ctx);
                        }
                    });
                }
            });
        });
        assert_eq!(parallel, serial, "{threads} threads");
    }
}
