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

/// Parse the free space (in bytes) from `df -Pk <path>` output.
pub fn parse_df_free(text: &str) -> Option<u64> {
    let line = text.lines().nth(1)?;
    let kib: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(kib * 1024)
}

/// Free space on the filesystem that holds `path`.
pub fn free_bytes(path: &std::path::Path) -> Result<u64, String> {
    let out = run(Command::new("df").arg("-Pk").arg(path), "df")?;
    parse_df_free(&out).ok_or_else(|| "cannot read the free disk space from df".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_free_space_from_df() {
        let out = "Filesystem     1024-blocks     Used Available Capacity Mounted on\n/dev/sda1         78643200 66846720   9017344      89% /\n";
        assert_eq!(parse_df_free(out), Some(9017344 * 1024));
        assert_eq!(parse_df_free("garbage"), None);
    }
}
