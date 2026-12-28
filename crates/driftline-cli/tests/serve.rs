//! Runs the built binary's `serve` command: bad arguments exit 2, and a started server
//! answers a state-hash call with the hash `run` reaches at the same tick and seed.

use std::fmt::Write;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use connectrpc::client::{ClientConfig, HttpClient};
use driftline_proto::v1::{GetStateHashRequest, ObservationServiceClient};

/// The committed benchmark rules.
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/rules.toml");
const BIN: &str = env!("CARGO_BIN_EXE_driftline-cli");

/// A started server, killed when dropped.
struct Served(Child);

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn bad_arguments_exit_2_with_usage() {
    for args in [
        vec!["serve"],
        vec!["serve", RULES],
        vec!["serve", RULES, "--seed", "1", "--listen", "not-an-address"],
        vec!["serve", RULES, "--seed", "1", "--ticks", "5"],
    ] {
        let out = Command::new(BIN).args(&args).output().expect("run");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8(out.stderr).expect("UTF-8");
        assert!(err.contains("driftline-cli serve"), "{args:?}: {err}");
    }
}

#[test]
fn a_missing_rules_file_exits_1() {
    let out = Command::new(BIN)
        .args(["serve", "/no/such/rules.toml", "--seed", "1"])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn the_state_hash_over_the_wire_equals_the_hash_of_a_headless_run() {
    let mut child = Command::new(BIN)
        .args(["serve", RULES, "--seed", "5", "--listen", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("start serve");
    let stdout = child.stdout.take().expect("piped");
    let _served = Served(child);
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("the address line");
    let addr = line
        .trim()
        .strip_prefix("listening on ")
        .expect("address line")
        .to_owned();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let (tick, hash) = runtime.block_on(async {
        let config = ClientConfig::new(format!("http://{addr}").parse().expect("URI"));
        let client = ObservationServiceClient::new(HttpClient::plaintext(), config);
        let response = client
            .get_state_hash(GetStateHashRequest::default())
            .await
            .expect("call");
        let view = response.view();
        (view.tick, view.hash.to_vec())
    });

    let out = Command::new(BIN)
        .args(["run", RULES, "--seed", "5", "--ticks", &tick.to_string()])
        .output()
        .expect("run");
    let expected = String::from_utf8(out.stdout).expect("UTF-8");
    let hex = hash.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    assert_eq!(hex, expected.trim(), "state hash at tick {tick}");
}
