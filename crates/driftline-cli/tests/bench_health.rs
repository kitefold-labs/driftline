//! Runs the built binary's `bench-health` command and the health options of `serve`. The
//! hidden `--ticks` and `--seeds` flags exist only in a `test-protocol` build: without it they
//! are unknown options and exit 2, so a release build can never run a non-protocol benchmark.

use std::process::{Command, Output};

/// The committed benchmark rules.
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/rules.toml");
const BIN: &str = env!("CARGO_BIN_EXE_driftline-cli");

fn run(args: &[&str]) -> Output {
    Command::new(BIN).args(args).output().expect("run")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[test]
fn missing_or_bad_arguments_exit_2_with_usage() {
    for args in [
        vec!["bench-health"],
        vec!["bench-health", RULES, "--bogus", "1"],
        vec!["bench-health", RULES, "--tiles"],
        vec!["bench-health", RULES, "--tiles", "99999"],
        vec!["bench-health", RULES, "--organisms", "4294967296"],
        vec!["bench-health", RULES, "--organisms", "x"],
        vec!["bench-health", RULES, "--tiles", "1", "--tiles", "2"],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(
            err.contains("driftline-cli bench-health"),
            "{args:?}: {err}"
        );
    }
}

#[test]
fn a_bad_rules_file_or_world_shape_exits_1() {
    let out = run(&["bench-health", "/no/such/rules.toml"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("cannot read"));
    // More founders per tile than the rules allow: no world, so no benchmark.
    let out = run(&["bench-health", RULES, "--organisms", "6000"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("cannot build the world"));
}

#[cfg(not(feature = "test-protocol"))]
#[test]
fn without_the_test_protocol_feature_the_override_flags_exit_2() {
    for args in [
        vec!["bench-health", RULES, "--ticks", "10"],
        vec!["bench-health", RULES, "--seeds", "2"],
        vec!["serve", RULES, "--seed", "1", "--ticks", "10"],
        vec!["serve", RULES, "--seed", "1", "--seeds", "2"],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(text(&out.stderr).contains("unknown option"), "{args:?}");
    }
}

#[cfg(feature = "test-protocol")]
mod with_the_feature {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Stdio};

    /// A started server, killed when dropped.
    struct Served(Child);

    impl Drop for Served {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    use connectrpc::ErrorCode;
    use connectrpc::client::{ClientConfig, HttpClient};
    use driftline_proto::v1::{
        ExperimentServiceClient, GetHealthMatrixRequest, HealthProvenance, HealthVerdict,
    };

    #[test]
    fn a_tiny_benchmark_prints_a_non_protocol_matrix_that_is_not_scored() {
        let args = [
            "bench-health",
            RULES,
            "--organisms",
            "50",
            "--ticks",
            "100",
            "--seeds",
            "3",
        ];
        let out = run(&args);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        let matrix: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
        assert_eq!(matrix["provenance"]["kind"], "non_protocol");
        assert_eq!(matrix["provenance"]["ticks"], 100);
        assert_eq!(matrix["provenance"]["seed_count"], 3);
        assert_eq!(matrix["adaptive_verdict"], "not_scored");
        assert_eq!(matrix["non_plateau_verdict"], "not_scored");
        assert_eq!(matrix["seeds"].as_array().expect("seeds").len(), 3);
        let tiers: Vec<_> = matrix["adaptive"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|r| {
                (
                    r["tier"].as_str().expect("tier"),
                    r["verdict"].as_str().expect("v"),
                )
            })
            .collect();
        assert_eq!(tiers[2], ("meso", "not_available"));
        // The same arguments give the same bytes.
        assert_eq!(run(&args).stdout, out.stdout);
    }

    #[test]
    fn override_flags_out_of_range_are_usage_errors() {
        for args in [
            vec!["bench-health", RULES, "--ticks", "0"],
            vec!["bench-health", RULES, "--seeds", "0"],
            vec!["bench-health", RULES, "--seeds", "4294967296"],
            // The last of the ten sub-windows would have no census step.
            vec!["bench-health", RULES, "--ticks", "105"],
            vec!["bench-health", RULES, "--ticks", "x"],
            vec!["bench-health", RULES, "--ticks"],
        ] {
            let out = run(&args);
            assert_eq!(out.status.code(), Some(2), "{args:?}");
        }
    }

    /// A served tiny benchmark, polled as a client does: `unavailable` with a retry hint
    /// until the matrix arrives, then the same matrix again.
    #[test]
    fn served_with_the_override_the_matrix_arrives_by_polling_and_is_not_scored() {
        let mut child = Command::new(BIN)
            .args([
                "serve",
                RULES,
                "--seed",
                "5",
                "--listen",
                "127.0.0.1:0",
                "--ticks",
                "60",
                "--seeds",
                "3",
            ])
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
        runtime.block_on(async {
            let config = ClientConfig::new(format!("http://{addr}").parse().expect("URI"));
            let client = ExperimentServiceClient::new(HttpClient::plaintext(), config);
            let first = client
                .get_health_matrix(GetHealthMatrixRequest::default())
                .await
                .expect_err("the first call starts the job");
            assert_eq!(first.code, ErrorCode::Unavailable);
            let mut json = None;
            for _ in 0..600 {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                match client
                    .get_health_matrix(GetHealthMatrixRequest::default())
                    .await
                {
                    Ok(response) => {
                        let view = response.view();
                        assert_eq!(
                            view.provenance,
                            HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL
                        );
                        assert_eq!(
                            view.adaptive_verdict,
                            HealthVerdict::HEALTH_VERDICT_NOT_SCORED
                        );
                        assert_eq!((view.ticks, view.seed_count), (60, 3));
                        json = Some(view.matrix_json.to_owned());
                        break;
                    }
                    Err(e) => assert_eq!(e.code, ErrorCode::Unavailable, "{e:?}"),
                }
            }
            let json = json.expect("the matrix arrives");
            assert!(json.contains("\"kind\": \"non_protocol\""));
            let again = client
                .get_health_matrix(GetHealthMatrixRequest::default())
                .await
                .expect("cached");
            assert_eq!(again.view().matrix_json, json.as_str());
        });
    }
}
