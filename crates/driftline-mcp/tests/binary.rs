//! The built binary's start-up: usage errors exit 2, an endpoint nobody answers on exits 1
//! with a clear message, and stdout carries nothing but MCP messages (so nothing here).

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_driftline-mcp");

fn run(args: &[&str]) -> std::process::Output {
    Command::new(BIN)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run")
}

#[test]
fn a_bad_flag_or_url_exits_2_with_usage_on_stderr() {
    for args in [
        &["--bogus"][..],
        &["--endpoint"],
        &["--endpoint", "not a url"],
        &["--endpoint", "https://127.0.0.1:8650"],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: stdout is for MCP only");
        let err = String::from_utf8(out.stderr).expect("UTF-8");
        assert!(err.contains("usage: driftline-mcp"), "{args:?}: {err}");
    }
}

#[test]
fn an_endpoint_nobody_answers_on_exits_1_with_a_clear_message() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("address").port()
    };
    let endpoint = format!("http://127.0.0.1:{port}");
    let out = run(&["--endpoint", &endpoint]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty(), "stdout is for MCP only");
    let err = String::from_utf8(out.stderr).expect("UTF-8");
    assert!(err.contains("cannot reach `driftline-cli serve`"), "{err}");
    assert!(err.contains(&endpoint), "{err}");
}
