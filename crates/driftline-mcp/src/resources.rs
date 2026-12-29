//! The Resources: `epoch`, `health` and `genome`, each one RPC and a JSON body.
//!
//! JSON format. Hashes are lowercase hex. 64-bit integers built here are decimal strings, as
//! in the Protobuf JSON mapping, so no client rounds them. There are no floats. The one
//! exception is the benchmark `matrix`, which is embedded exactly as `serve` wrote it, so its
//! 64-bit integers stay plain JSON numbers.

use std::fmt::Write;

use connectrpc::ErrorCode;
use driftline_proto::v1::{
    GetGenomeByHashResponse, GetHealthMatrixResponse, GetStateHashResponse, HealthProvenance,
    HealthVerdict,
};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::error::{BackendError, CallError, Failure};

/// The id of the one world `serve` hosts.
pub const WORLD_ID: &str = "default";

/// URI of the epoch resource.
pub const EPOCH_URI: &str = "driftline://world/default/epoch";
/// URI of the health resource.
pub const HEALTH_URI: &str = "driftline://world/default/health";
/// URI template of the genome resource.
pub const GENOME_TEMPLATE: &str = "driftline://genome/{blake3_hash}";
/// What every body is: JSON text.
pub const MIME: &str = "application/json";

/// What a resource URI names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The tick and state hash.
    Epoch,
    /// The health matrix.
    Health,
    /// A genome by its BLAKE3 hash.
    Genome([u8; 32]),
}

/// Why a URI names no resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UriError {
    /// No such resource.
    NotFound(String),
    /// A genome hash that is not 64 hex digits.
    BadHash(String),
}

/// Lowercase hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// The 32 bytes of a 64-digit hex string, in either case.
fn parse_hash(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut hash = [0_u8; 32];
    for (byte, pair) in hash.iter_mut().zip(text.as_bytes().chunks(2)) {
        let digits = std::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(digits, 16).ok()?;
    }
    Some(hash)
}

/// Resolves a resource URI. The hash of a genome is checked here, before any call.
///
/// # Errors
/// [`UriError::NotFound`] for an unknown resource or world, [`UriError::BadHash`] for a hash
/// that is not 64 hex digits.
pub fn parse_uri(uri: &str) -> Result<Target, UriError> {
    if let Some(hash) = uri.strip_prefix("driftline://genome/") {
        return parse_hash(hash)
            .map(Target::Genome)
            .ok_or_else(|| UriError::BadHash(format!("`{hash}` is not 64 hex digits")));
    }
    let Some(rest) = uri.strip_prefix("driftline://world/") else {
        return Err(UriError::NotFound(format!("no resource has the URI {uri}")));
    };
    let (world, name) = rest.split_once('/').unwrap_or((rest, ""));
    if world != WORLD_ID {
        return Err(UriError::NotFound(format!(
            "no world `{world}`; the only world is `{WORLD_ID}`"
        )));
    }
    match name {
        "epoch" => Ok(Target::Epoch),
        "health" => Ok(Target::Health),
        _ => Err(UriError::NotFound(format!(
            "no resource {uri}; the world has `epoch` and `health` (the ledger is not served yet)"
        ))),
    }
}

/// The JSON text of a value that cannot fail to serialize.
fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// Body of the epoch resource: the tick and the state hash. Epoch details are not served.
#[must_use]
pub fn epoch_body(response: &GetStateHashResponse) -> String {
    json(&serde_json::json!({
        "world_id": WORLD_ID,
        "tick": response.tick.to_string(),
        "state_hash": hex(&response.hash),
        "epoch": null,
        "note": "epoch details are not served yet; only the tick and the state hash are",
    }))
}

/// Body of the genome resource: the canonical encoding of the genome, in hex.
#[must_use]
pub fn genome_body(hash: &[u8; 32], response: &GetGenomeByHashResponse) -> String {
    json(&serde_json::json!({
        "blake3_hash": hex(hash),
        "genome": hex(&response.genome),
    }))
}

fn provenance_name(value: HealthProvenance) -> Option<&'static str> {
    match value {
        HealthProvenance::HEALTH_PROVENANCE_PROTOCOL => Some("Protocol"),
        HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL => Some("NonProtocol"),
        HealthProvenance::HEALTH_PROVENANCE_UNSPECIFIED => None,
    }
}

fn verdict_name(value: HealthVerdict) -> Option<&'static str> {
    match value {
        HealthVerdict::HEALTH_VERDICT_PASS => Some("Pass"),
        HealthVerdict::HEALTH_VERDICT_FAIL => Some("Fail"),
        HealthVerdict::HEALTH_VERDICT_NOT_AVAILABLE => Some("NotAvailable"),
        HealthVerdict::HEALTH_VERDICT_NOT_COMPUTED => Some("NotComputed"),
        HealthVerdict::HEALTH_VERDICT_NOT_SCORED => Some("NotScored"),
        HealthVerdict::HEALTH_VERDICT_UNSPECIFIED => None,
    }
}

/// A finished benchmark.
#[derive(Serialize)]
struct Complete<'a> {
    status: &'static str,
    matrix: &'a RawValue,
    provenance: &'static str,
    adaptive_verdict: &'static str,
    non_plateau_verdict: &'static str,
    ticks: String,
}

/// A benchmark that is still running.
#[derive(Serialize)]
struct Running<'a> {
    status: &'static str,
    retry_after_seconds: &'a str,
    message: &'a str,
}

/// The body for a `GetHealthMatrix` call, shared by the health resource and the benchmark
/// tool. `unavailable` with a `retry-after` header means the benchmark is running, which is a
/// normal result; any other failure is an error.
///
/// `matrix` is `matrix_json` embedded unchanged. Provenance and verdicts come from the typed
/// fields, never from inside the matrix, and `measures` is not used.
///
/// # Errors
/// The call's own failure, or [`Failure::Bad`] if `matrix_json` is not valid JSON or a typed
/// field is unspecified.
pub fn health_body(call: Result<GetHealthMatrixResponse, CallError>) -> Result<String, Failure> {
    let response = match call {
        Ok(response) => response,
        Err(CallError::Backend(BackendError {
            code: ErrorCode::Unavailable,
            message,
            retry_after: Some(seconds),
        })) => {
            return Ok(json(&Running {
                status: "running",
                retry_after_seconds: &seconds,
                message: &message,
            }));
        }
        Err(e) => return Err(e.into()),
    };
    let matrix = RawValue::from_string(response.matrix_json.clone())
        .map_err(|e| Failure::Bad(format!("the server's matrix_json is not valid JSON: {e}")))?;
    let unknown = |field: &str| Failure::Bad(format!("the server sent an unknown {field}"));
    let provenance = response
        .provenance
        .as_known()
        .and_then(provenance_name)
        .ok_or_else(|| unknown("provenance"))?;
    let adaptive_verdict = response
        .adaptive_verdict
        .as_known()
        .and_then(verdict_name)
        .ok_or_else(|| unknown("adaptive_verdict"))?;
    let non_plateau_verdict = response
        .non_plateau_verdict
        .as_known()
        .and_then(verdict_name)
        .ok_or_else(|| unknown("non_plateau_verdict"))?;
    Ok(json(&Complete {
        status: "complete",
        matrix: &matrix,
        provenance,
        adaptive_verdict,
        non_plateau_verdict,
        ticks: response.ticks.to_string(),
    }))
}

#[cfg(test)]
mod tests;
