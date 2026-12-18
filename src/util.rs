use std::io::Write;
use std::process::{Command, Stdio};

/// Run a command and return its standard output; the error carries its standard error.
pub fn run(cmd: &mut Command, what: &str) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{what}: cannot run: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!("{what} failed ({}): {}", out.status, err.trim()))
    }
}

/// Run a command with `input` on its standard input and return its standard output as bytes.
pub fn run_with_input(cmd: &mut Command, input: &[u8], what: &str) -> Result<Vec<u8>, String> {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{what}: cannot run: {e}"))?;
    child.stdin.take().ok_or("no stdin")?.write_all(input).map_err(|e| format!("{what}: {e}"))?;
    let out = child.wait_with_output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!("{what} failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()))
    }
}
