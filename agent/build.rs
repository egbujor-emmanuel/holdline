//! Builds the packet programs with their own toolchain, as virtax builds its own.
use std::path::PathBuf;
use std::process::Command;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    for watched in [
        "../programs/src",
        "../programs/Cargo.toml",
        "../programs/Cargo.lock",
        "../maps/src",
    ] {
        println!("cargo::rerun-if-changed={watched}");
    }
    let target = out.join("programs");
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir("../programs")
        .args(["build", "--release", "--target-dir"])
        .arg(&target)
        .env(
            "CARGO_ENCODED_RUSTFLAGS",
            "-Cdebuginfo=2\x1f-Clink-arg=--btf",
        );
    for inherited in [
        "RUSTUP_TOOLCHAIN",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_TARGET_DIR",
    ] {
        cargo.env_remove(inherited);
    }
    if !cargo.status()?.success() {
        return Err("the packet programs do not build".into());
    }
    std::fs::copy(
        target.join("bpfel-unknown-none/release/holdline-programs"),
        out.join("holdline-programs"),
    )?;
    Ok(())
}
