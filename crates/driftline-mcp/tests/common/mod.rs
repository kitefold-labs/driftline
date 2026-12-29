//! An in-memory `Backend` that answers like `driftline-cli serve`, for the tests.
//! (Test files include it with `mod common;`, and each may leave some items unused.)
#![allow(dead_code, unreachable_pub, missing_docs)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use connectrpc::ErrorCode;
use driftline_mcp::{Backend, BackendError};
use driftline_proto::v1::{
    GetGenomeByHashResponse, GetHealthMatrixResponse, GetStateHashResponse, HealthProvenance,
    HealthVerdict, QueryPhylogenySqlResponse, RunShadowControlRequest, RunShadowControlResponse,
    SqlRow,
};

/// What the fake answers and what it was asked.
pub struct State {
    pub tick: u64,
    pub epoch: Result<(), BackendError>,
    pub health: Result<GetHealthMatrixResponse, BackendError>,
    pub genome: Result<GetGenomeByHashResponse, BackendError>,
    pub shadow: Result<RunShadowControlResponse, BackendError>,
    pub sql: Result<QueryPhylogenySqlResponse, BackendError>,
    /// Calls that never finish, to test limits and cancellation.
    pub hang: bool,
    pub hashes: Vec<Vec<u8>>,
    pub shadow_requests: Vec<RunShadowControlRequest>,
    pub sqls: Vec<String>,
    pub health_calls: usize,
}

/// A finished matrix: a 64-bit value above 2^53 as a plain number, and a `provenance` string
/// inside the matrix that disagrees with the typed field.
pub fn complete_matrix() -> GetHealthMatrixResponse {
    GetHealthMatrixResponse {
        provenance: HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL.into(),
        adaptive_verdict: HealthVerdict::HEALTH_VERDICT_NOT_SCORED.into(),
        non_plateau_verdict: HealthVerdict::HEALTH_VERDICT_NOT_SCORED.into(),
        ticks: 100,
        seed_count: 2,
        matrix_json: r#"{"provenance":"Protocol","big":9007199254740993,"max":18446744073709551615,"rows":[{"a":1}]}"#
            .into(),
        ..Default::default()
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            tick: 10,
            epoch: Ok(()),
            health: Ok(complete_matrix()),
            genome: Ok(GetGenomeByHashResponse {
                genome: vec![0xde, 0xad, 0xbe, 0xef],
                ..Default::default()
            }),
            shadow: Ok(RunShadowControlResponse {
                matches: true,
                tick: 7,
                live_hash: vec![1; 32],
                shadow_hash: vec![2; 32],
                live_genotypes: 3,
                shadow_genotypes: 4,
                ..Default::default()
            }),
            sql: Ok(QueryPhylogenySqlResponse {
                columns: vec!["hash".into(), "n".into()],
                rows: vec![SqlRow {
                    cells: vec!["ab".into(), "5".into()],
                    ..Default::default()
                }],
                ..Default::default()
            }),
            hang: false,
            hashes: Vec::new(),
            shadow_requests: Vec::new(),
            sqls: Vec::new(),
            health_calls: 0,
        }
    }
}

#[derive(Clone, Default)]
pub struct Fake {
    pub state: Arc<Mutex<State>>,
    /// Set when a hanging call is dropped.
    pub dropped: Arc<AtomicBool>,
}

struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Fake {
    pub fn with(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().expect("lock"));
    }

    pub fn get<T>(&self, f: impl FnOnce(&State) -> T) -> T {
        f(&self.state.lock().expect("lock"))
    }

    /// Hangs, if asked to, until dropped.
    async fn maybe_hang(&self) {
        if self.get(|s| s.hang) {
            let _guard = SetOnDrop(Arc::clone(&self.dropped));
            std::future::pending::<()>().await;
        }
    }
}

pub fn unavailable_with_retry(seconds: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Unavailable,
        "the health benchmark is running; ask again in 5 seconds",
    )
    .with_retry_after(seconds)
}

impl Backend for Fake {
    async fn get_state_hash(&self) -> Result<GetStateHashResponse, BackendError> {
        self.maybe_hang().await;
        let mut s = self.state.lock().expect("lock");
        s.epoch.clone()?;
        s.tick += 1;
        Ok(GetStateHashResponse {
            tick: s.tick,
            hash: vec![0xab; 32],
            ..Default::default()
        })
    }

    async fn get_health_matrix(&self) -> Result<GetHealthMatrixResponse, BackendError> {
        self.maybe_hang().await;
        let mut s = self.state.lock().expect("lock");
        s.health_calls += 1;
        s.health.clone()
    }

    async fn get_genome_by_hash(
        &self,
        hash: Vec<u8>,
    ) -> Result<GetGenomeByHashResponse, BackendError> {
        self.maybe_hang().await;
        let mut s = self.state.lock().expect("lock");
        s.hashes.push(hash);
        s.genome.clone()
    }

    async fn run_shadow_control(
        &self,
        request: RunShadowControlRequest,
    ) -> Result<RunShadowControlResponse, BackendError> {
        self.maybe_hang().await;
        let mut s = self.state.lock().expect("lock");
        s.shadow_requests.push(request);
        s.shadow.clone()
    }

    async fn query_phylogeny_sql(
        &self,
        sql: String,
    ) -> Result<QueryPhylogenySqlResponse, BackendError> {
        self.maybe_hang().await;
        let mut s = self.state.lock().expect("lock");
        s.sqls.push(sql);
        s.sql.clone()
    }
}
