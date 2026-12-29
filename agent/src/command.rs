//! Runs the host's own tools, and says what they said when they fail.

use std::io::Write as _;
use std::process::{Command, Stdio};

use anyhow::Context;

pub fn run(program: &str, words: &[&str]) -> anyhow::Result<String> {
    given(program, words, "")
}

/// Runs `program` with `input` on its standard input.
pub fn given(program: &str, words: &[&str], input: &str) -> anyhow::Result<String> {
    let mut child = Command::new(program)
        .args(words)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{program} is not run"))?;
    child
        .stdin
        .take()
        .with_context(|| format!("{program} takes no input"))?
        .write_all(input.as_bytes())?;
    let output = child.wait_with_output()?;
    anyhow::ensure!(
        output.status.success(),
        "{program} {}: {}",
        words.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
