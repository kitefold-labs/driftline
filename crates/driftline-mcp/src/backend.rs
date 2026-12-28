//! The seam between the MCP surface and `driftline-cli serve`: one method per RPC used.
//! The production implementation is the Connect client, and tests use a fake.

use std::future::Future;

use connectrpc::ConnectError;
use connectrpc::client::{ClientConfig, HttpClient};
use driftline_proto::v1::{
    ExperimentServiceClient, GetGenomeByHashRequest, GetGenomeByHashResponse,
    GetHealthMatrixRequest, GetHealthMatrixResponse, GetStateHashRequest, GetStateHashResponse,
    ObservationServiceClient, QueryPhylogenySqlRequest, QueryPhylogenySqlResponse,
    RunShadowControlRequest, RunShadowControlResponse,
};

use crate::error::BackendError;

/// The five RPCs of `serve` that the Resources and Tools call.
pub trait Backend: Send + Sync + 'static {
    /// `ObservationService.GetStateHash`.
    fn get_state_hash(
        &self,
    ) -> impl Future<Output = Result<GetStateHashResponse, BackendError>> + Send;

    /// `ExperimentService.GetHealthMatrix`. The first call starts the benchmark and is
    /// `unavailable` with a `retry-after` value.
    fn get_health_matrix(
        &self,
    ) -> impl Future<Output = Result<GetHealthMatrixResponse, BackendError>> + Send;

    /// `ObservationService.GetGenomeByHash`.
    fn get_genome_by_hash(
        &self,
        hash: Vec<u8>,
    ) -> impl Future<Output = Result<GetGenomeByHashResponse, BackendError>> + Send;

    /// `ExperimentService.RunShadowControl`.
    fn run_shadow_control(
        &self,
        request: RunShadowControlRequest,
    ) -> impl Future<Output = Result<RunShadowControlResponse, BackendError>> + Send;

    /// `ExperimentService.QueryPhylogenySql`. The SQL is forwarded unchanged.
    fn query_phylogeny_sql(
        &self,
        sql: String,
    ) -> impl Future<Output = Result<QueryPhylogenySqlResponse, BackendError>> + Send;
}

/// The Connect client of one `serve` endpoint. It sets no time limit of its own: the caller
/// applies [`crate::Limits`] to each call.
#[derive(Clone)]
pub struct ConnectBackend {
    observation: ObservationServiceClient<HttpClient>,
    experiment: ExperimentServiceClient<HttpClient>,
}

impl ConnectBackend {
    /// A client for the plaintext endpoint at `base`, such as `http://127.0.0.1:8650`.
    #[must_use]
    pub fn new(base: http::Uri) -> Self {
        let config = ClientConfig::new(base);
        Self {
            observation: ObservationServiceClient::new(HttpClient::plaintext(), config.clone()),
            experiment: ExperimentServiceClient::new(HttpClient::plaintext(), config),
        }
    }
}

/// A Connect error with its code, message and `retry-after` header.
fn backend_error(e: &ConnectError) -> BackendError {
    let error = BackendError::new(e.code, e.message.clone().unwrap_or_default());
    match e
        .response_headers()
        .get(http::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
    {
        Some(seconds) => error.with_retry_after(seconds),
        None => error,
    }
}

impl Backend for ConnectBackend {
    async fn get_state_hash(&self) -> Result<GetStateHashResponse, BackendError> {
        let response = self
            .observation
            .get_state_hash(GetStateHashRequest::default())
            .await
            .map_err(|e| backend_error(&e))?;
        Ok(response.into_owned())
    }

    async fn get_health_matrix(&self) -> Result<GetHealthMatrixResponse, BackendError> {
        let response = self
            .experiment
            .get_health_matrix(GetHealthMatrixRequest::default())
            .await
            .map_err(|e| backend_error(&e))?;
        Ok(response.into_owned())
    }

    async fn get_genome_by_hash(
        &self,
        hash: Vec<u8>,
    ) -> Result<GetGenomeByHashResponse, BackendError> {
        let request = GetGenomeByHashRequest {
            hash,
            ..Default::default()
        };
        let response = self
            .observation
            .get_genome_by_hash(request)
            .await
            .map_err(|e| backend_error(&e))?;
        Ok(response.into_owned())
    }

    async fn run_shadow_control(
        &self,
        request: RunShadowControlRequest,
    ) -> Result<RunShadowControlResponse, BackendError> {
        let response = self
            .experiment
            .run_shadow_control(request)
            .await
            .map_err(|e| backend_error(&e))?;
        Ok(response.into_owned())
    }

    async fn query_phylogeny_sql(
        &self,
        sql: String,
    ) -> Result<QueryPhylogenySqlResponse, BackendError> {
        let request = QueryPhylogenySqlRequest {
            sql,
            ..Default::default()
        };
        let response = self
            .experiment
            .query_phylogeny_sql(request)
            .await
            .map_err(|e| backend_error(&e))?;
        Ok(response.into_owned())
    }
}
