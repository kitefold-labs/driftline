//! Records the commit and the compiler the binary is built from, for the `bench` report.

use std::process::Command;

/// The trimmed standard output of a command, or `unknown` if it cannot be run or fails.
fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map_or_else(|| "unknown".to_owned(), |text| text.trim().to_owned())
}

fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let commit = output("git", &["rev-parse", "HEAD"]);
    println!("cargo::rustc-env=DRIFTLINE_COMMIT={commit}");
    let version = output(&rustc, &["--version"]);
    println!("cargo::rustc-env=DRIFTLINE_RUSTC={version}");
    // Git appends to this log on every commit and checkout. Without a git directory the
    // path is missing, and cargo then reruns this script on every build.
    println!("cargo::rerun-if-changed=../../.git/logs/HEAD");
}
