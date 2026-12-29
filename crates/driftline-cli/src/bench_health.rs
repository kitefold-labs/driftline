//! `driftline-cli bench-health`: runs the pre-registered benchmark (design doc section 10)
//! and prints the Ecological Health Matrix as JSON. The endpoint's `GetHealthMatrix` runs
//! the same [`run_benchmark`].

use driftline_core::rules::Rules;
use driftline_telemetry::metrics::{RunParams, run_benchmark};

use super::Failure;

/// Runs the benchmark for `params` on worlds of `shape` (tiles, founders per tile) and
/// prints the matrix, with its provenance, as JSON. A full protocol run takes about an hour.
///
/// # Errors
/// [`Failure::Failed`] if a world cannot be built or a metric cannot be computed.
pub(crate) fn run(
    path: &str,
    rules: &Rules,
    shape: (u16, u32),
    params: &RunParams,
) -> Result<(), Failure> {
    let matrix =
        run_benchmark(rules, shape, params).map_err(|e| Failure::Failed(format!("{path}: {e}")))?;
    println!("{}", matrix.to_json());
    Ok(())
}
