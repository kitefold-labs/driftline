//! Generates the Rust types and the Connect services from `proto/` into `OUT_DIR`.
//! Needs `buf` on `PATH`; nothing generated is committed.

fn main() {
    // `buf build` reads `proto/buf.yaml` from the working directory, and the files
    // are named relative to it.
    std::env::set_current_dir("../../proto").expect("proto/ exists");
    connectrpc_build::Config::new()
        .use_buf()
        .files(&[
            "driftline/v1/common.proto",
            "driftline/v1/observation.proto",
            "driftline/v1/world_control.proto",
            "driftline/v1/experiment.proto",
        ])
        .include_file("_connectrpc.rs")
        .compile()
        .expect("generate the Rust types (is `buf` on PATH?)");
    // cargo resolves this against the package directory, not the working directory.
    println!("cargo::rerun-if-changed=../../proto");
}
