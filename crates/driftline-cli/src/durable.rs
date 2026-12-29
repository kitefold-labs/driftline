//! The commands that use a data directory: `run --data-dir`, `replay` and `recover`.

use std::path::Path;

use driftline_core::micro::Element;
use driftline_durability::{
    Config, Durable, DurableError, Recovery, Request, Shape, recover, replay_dir,
    store::{CHAIN, hex},
};

use driftline_durability::log::scan;

use super::{Failure, ORGANISMS, TILES};

/// How `run --data-dir` is set up.
pub(crate) struct Settings {
    /// `--macro-tick`: ticks per Macro Tick of a new run. An existing run keeps its own.
    pub(crate) macro_tick: Option<u64>,
    /// `--checkpoint-every`: Macro Ticks between checkpoints.
    pub(crate) checkpoint_every: Option<u64>,
    /// `--perturb tick,tile,amount`: a test hook that adds carbon to cell (0, 0).
    pub(crate) perturb: Option<(u64, u16, i32)>,
}

fn failed(path: &Path) -> impl Fn(DurableError) -> Failure + '_ {
    move |e| Failure::Failed(format!("{}: {e}", path.display()))
}

fn config(macro_tick: Option<u64>, checkpoint_every: Option<u64>) -> Config {
    let mut cfg = Config::new(env!("DRIFTLINE_COMMIT"));
    cfg.macro_tick = macro_tick.unwrap_or(cfg.macro_tick);
    cfg.checkpoint_every = checkpoint_every.unwrap_or(cfg.checkpoint_every);
    cfg
}

/// Warns that the run in `durable` goes on in an epoch stamped with another engine build.
fn warn_engine_changed(durable: &Durable, found: &Recovery) {
    if found.engine_changed {
        eprintln!(
            "warning: epoch {} was started by engine build {}, and this is build {}; the epoch keeps its old stamp",
            durable.epoch().epoch_id,
            durable.epoch().engine_git_sha,
            env!("DRIFTLINE_COMMIT")
        );
    }
}

/// Parses `tick,tile,amount`.
pub(crate) fn parse_perturb(value: &str) -> Result<(u64, u16, i32), String> {
    let bad = || format!("--perturb must be tick,tile,amount (whole numbers), not `{value}`");
    let mut parts = value.split(',');
    let (Some(tick), Some(tile), Some(amount), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    Ok((
        tick.parse().map_err(|_| bad())?,
        tile.parse().map_err(|_| bad())?,
        amount.parse().map_err(|_| bad())?,
    ))
}

/// Runs the world in `dir` to `ticks`, starting it if the directory is empty and resuming
/// it otherwise, and prints the state hash. Resuming with other rules queues them as a
/// rules change, which starts a new epoch at the next Macro Tick boundary. If `ticks` stops
/// before that boundary, the change is dropped and a note on stderr says so.
pub(crate) fn run(
    dir: &Path,
    rules_bytes: &[u8],
    seed: u64,
    ticks: u64,
    settings: &Settings,
) -> Result<(), Failure> {
    let failed = failed(dir);
    let cfg = config(settings.macro_tick, settings.checkpoint_every);
    let chain = dir.join(CHAIN);
    let held = !scan(&chain)
        .map_err(|e| Failure::Failed(format!("{}: {e}", chain.display())))?
        .records
        .is_empty();
    let mut durable = if held {
        if settings.perturb.is_some() || settings.macro_tick.is_some() {
            return Err(Failure::Usage(
                "--perturb and --macro-tick only apply when starting a new run".into(),
            ));
        }
        let (mut durable, found) = recover(dir, cfg, &mut ()).map_err(&failed)?;
        warn_engine_changed(&durable, &found);
        if found.torn_chain || found.torn_wal || found.skipped_checkpoints > 0 {
            eprintln!(
                "recovered: dropped a torn chain tail: {}, a torn log tail: {}, skipped {} checkpoint(s)",
                found.torn_chain, found.torn_wal, found.skipped_checkpoints
            );
        }
        if durable.world().state().seed != seed {
            return Err(Failure::Failed(format!(
                "{}: the run there has seed {}, not {seed}",
                dir.display(),
                durable.world().state().seed
            )));
        }
        if driftline_core::rules_hash(rules_bytes) != durable.epoch().rules_toml_hash {
            durable.queue_rules(rules_bytes.to_vec()).map_err(&failed)?;
        }
        durable
    } else {
        let shape = Shape {
            seed,
            tiles: TILES,
            organisms: ORGANISMS,
        };
        let mut durable =
            Durable::create(dir, rules_bytes, shape, cfg, &mut ()).map_err(&failed)?;
        if let Some((apply_tick, tile, amount)) = settings.perturb {
            durable
                .submit(Request {
                    apply_tick,
                    kind: 1,
                    tile,
                    x: 0,
                    y: 0,
                    element: Element::Carbon,
                    amount,
                })
                .map_err(&failed)?;
        }
        durable
    };
    let tick = durable.tick();
    let Some(left) = ticks.checked_sub(tick) else {
        return Err(Failure::Failed(format!(
            "{}: the run is already at tick {tick}, past --ticks {ticks}",
            dir.display()
        )));
    };
    durable.run(left, &mut ()).map_err(&failed)?;
    if driftline_core::rules_hash(rules_bytes) != durable.epoch().rules_toml_hash {
        eprintln!(
            "note: the rules change was not applied: it needs a Macro Tick boundary after tick {tick}, and the run stopped at tick {ticks}"
        );
    }
    println!("{}", hex(&durable.world().hash()));
    Ok(())
}

/// `replay <dir> [--to-tick N]`: verifies the whole run against its hash chain.
pub(crate) fn replay(dir: &Path, to_tick: Option<u64>) -> Result<(), Failure> {
    let done = replay_dir(dir, &config(None, None), to_tick, &mut ()).map_err(failed(dir))?;
    println!(
        "verified {} Macro Ticks in {} epoch(s) up to tick {}, root {}",
        done.macro_ticks,
        done.epochs,
        done.tick,
        hex(&done.root)
    );
    Ok(())
}

/// `recover <dir>`: recovers the run and prints where it resumes.
pub(crate) fn recover_cmd(dir: &Path) -> Result<(), Failure> {
    let (durable, found) = recover(dir, config(None, None), &mut ()).map_err(failed(dir))?;
    warn_engine_changed(&durable, &found);
    println!(
        "recovered to tick {} from the checkpoint at tick {}, hash {}, root {}",
        found.tick,
        found.from_checkpoint,
        hex(&durable.world().hash()),
        hex(&durable.root())
    );
    if found.torn_chain || found.torn_wal {
        println!(
            "dropped a torn tail: chain log {}, perturbation log {}",
            found.torn_chain, found.torn_wal
        );
    }
    if found.skipped_checkpoints > 0 {
        println!(
            "skipped {} unusable checkpoint(s)",
            found.skipped_checkpoints
        );
    }
    Ok(())
}
