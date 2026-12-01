//! Driftline server and headless runner. For now it only validates rules files.

use std::process::ExitCode;

use driftline_core::rules::Rules;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [command, path] = args.as_slice() else {
        eprintln!("usage: driftline-cli validate-rules <rules.toml>");
        return ExitCode::from(2);
    };
    if command != "validate-rules" {
        eprintln!("unknown command `{command}`");
        eprintln!("usage: driftline-cli validate-rules <rules.toml>");
        return ExitCode::from(2);
    }

    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    match text.parse::<Rules>() {
        Ok(_) => {
            println!("{path}: ok");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {path}: {e}");
            ExitCode::FAILURE
        }
    }
}
