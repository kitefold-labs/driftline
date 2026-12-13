//! Records the commit and the compiler the binary is built from, for `bench` reports.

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
    let rustc = output(&rustc, &["--version"]);
    println!("cargo::rustc-env=DRIFTLINE_COMMIT={commit}");
    println!("cargo::rustc-env=DRIFTLINE_RUSTC={rustc}");
    // The reflog changes with every commit and checkout. Where it does not exist, cargo
    // reruns this script on every build, which is slower but never stale.
    println!("cargo::rerun-if-changed=../../.git/logs/HEAD");
}
