//! The health-matrix job of `GetHealthMatrix`: a single-flight benchmark on a worker thread
//! of its own, never the tick thread or a network task.
//!
//! The first call starts the benchmark and answers `unavailable` with a `retry-after` header
//! while it runs; so does every call until it ends. A client therefore **polls**: call, wait
//! for the hint, call again, until a matrix or a typed error comes back. After that every call
//! returns the same cached matrix or error: the benchmark runs once per server. The job
//! builds fresh worlds from the served rules and shape and never reads or touches the served
//! world. The request cannot choose the test, effect size, seed count or ticks; the
//! parameters are fixed when the server starts (the protocol's, or in a `test-protocol` build
//! the hidden `--ticks` and `--seeds`, which mark the matrix non-protocol and not scored).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use connectrpc::ConnectError;
use driftline_core::rules::Rules;
use driftline_proto::v1::{GetHealthMatrixResponse, HealthProvenance, HealthVerdict};
use driftline_telemetry::metrics::{
    HealthMatrix, MetricsError, Provenance, RunParams, Verdict, run_benchmark,
};

/// Seconds a client should wait before it asks again, for the `retry-after` header.
const RETRY_AFTER_SECONDS: &str = "5";

/// A benchmark failure, kept as the typed error every later call returns.
#[derive(Debug, Clone)]
struct Failed {
    /// The served rules and shape cannot build a benchmark world: a precondition, not a bug.
    precondition: bool,
    message: String,
}

enum State {
    Idle,
    Running,
    Done(Result<Arc<HealthMatrix>, Failed>),
}

/// The job: the served rules and shape, the fixed parameters, and its state.
pub(crate) struct HealthJob {
    rules: Rules,
    shape: (u16, u32),
    params: RunParams,
    state: Mutex<State>,
}

impl HealthJob {
    pub(crate) fn new(rules: Rules, shape: (u16, u32), params: RunParams) -> Arc<Self> {
        Arc::new(Self {
            rules,
            shape,
            params,
            state: Mutex::new(State::Idle),
        })
    }

    /// A job that is already running and never ends, for tests of the unavailable answer.
    #[cfg(test)]
    pub(crate) fn stuck(rules: Rules, shape: (u16, u32), params: RunParams) -> Arc<Self> {
        Arc::new(Self {
            rules,
            shape,
            params,
            state: Mutex::new(State::Running),
        })
    }

    /// Starts the benchmark if it has not started, and returns the matrix, the cached error,
    /// or `unavailable` with a retry hint while it runs.
    pub(crate) fn poll(self: &Arc<Self>) -> Result<Arc<HealthMatrix>, ConnectError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| ConnectError::internal("the health job state is poisoned"))?;
        match &*state {
            State::Done(Ok(matrix)) => return Ok(Arc::clone(matrix)),
            State::Done(Err(failed)) => return Err(failed.to_error()),
            State::Running => return Err(running()),
            State::Idle => {}
        }
        let job = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("health-bench".into())
            .spawn(move || job.run());
        *state = match spawned {
            Ok(_) => State::Running,
            Err(e) => State::Done(Err(Failed {
                precondition: false,
                message: format!("cannot start the benchmark thread: {e}"),
            })),
        };
        match &*state {
            State::Done(Err(failed)) => Err(failed.to_error()),
            _ => Err(running()),
        }
    }

    /// The worker thread: runs the benchmark and caches what it returns.
    fn run(&self) {
        let ran = catch_unwind(AssertUnwindSafe(|| {
            run_benchmark(&self.rules, self.shape, &self.params)
        }));
        let done = match ran {
            Ok(Ok(matrix)) => Ok(Arc::new(matrix)),
            Ok(Err(e)) => Err(Failed {
                precondition: matches!(e, MetricsError::World(_)),
                message: e.to_string(),
            }),
            Err(_) => Err(Failed {
                precondition: false,
                message: "the benchmark stopped unexpectedly".into(),
            }),
        };
        // A poisoned lock means a reader panicked holding it; its state is still ours to set.
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state = State::Done(done);
    }
}

impl Failed {
    fn to_error(&self) -> ConnectError {
        if self.precondition {
            ConnectError::failed_precondition(self.message.clone())
        } else {
            ConnectError::internal(self.message.clone())
        }
    }
}

/// `unavailable`, with the hint to ask again.
fn running() -> ConnectError {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::RETRY_AFTER,
        http::HeaderValue::from_static(RETRY_AFTER_SECONDS),
    );
    ConnectError::unavailable(format!(
        "the health benchmark is running; ask again in {RETRY_AFTER_SECONDS} seconds"
    ))
    .with_headers(headers)
}

/// The response for a finished matrix.
pub(crate) fn response(matrix: &HealthMatrix) -> GetHealthMatrixResponse {
    let verdict = |v: Verdict| match v {
        Verdict::Pass => HealthVerdict::HEALTH_VERDICT_PASS,
        Verdict::Fail => HealthVerdict::HEALTH_VERDICT_FAIL,
        Verdict::NotAvailable => HealthVerdict::HEALTH_VERDICT_NOT_AVAILABLE,
        Verdict::NotComputed => HealthVerdict::HEALTH_VERDICT_NOT_COMPUTED,
        Verdict::NotScored => HealthVerdict::HEALTH_VERDICT_NOT_SCORED,
    };
    GetHealthMatrixResponse {
        provenance: match matrix.provenance {
            Provenance::Protocol => HealthProvenance::HEALTH_PROVENANCE_PROTOCOL,
            Provenance::NonProtocol { .. } => HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL,
        }
        .into(),
        adaptive_verdict: verdict(matrix.adaptive_verdict).into(),
        non_plateau_verdict: verdict(matrix.non_plateau_verdict).into(),
        ticks: matrix.ticks,
        seed_count: matrix.seed_count,
        matrix_json: matrix.to_json(),
        ..Default::default()
    }
}
