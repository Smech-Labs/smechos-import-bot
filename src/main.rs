//! smechos-import-bot: imports Fedora dist-git recipes into smechos-rpm-recipes-upstream-rebuild,
//! authenticated as a GitHub App with short-lived, automatically renewed tokens.

mod import;
mod token;
mod util;

use std::io::BufRead;
use std::path::PathBuf;
use std::process::Command;

fn usage() {
    println!(
        "smechos-import-bot {}

Usage:
  smechos-import-bot import [options] <package>...
  smechos-import-bot token            check the GitHub App login (prints the expiry, never the token)
  smechos-import-bot credential get   git credential helper (used by --push)

import options:
  --target DIR     checkout of smechos-rpm-recipes-upstream-rebuild (default: current directory)
  --list FILE      read package names from FILE, one per line (# comments allowed)
  --branch NAME    Fedora branch (default: rawhide)
  --push           push the target branch afterwards, authenticated as the GitHub App
  --pause SECONDS  wait between packages, to be gentle with Fedora's servers (default: 1)
  --min-free-gb N  stop when the disk holding the target has less than N GB free (default: 6)

Environment: SMECHBOT_APP_ID, SMECHBOT_KEY (path of the App's .pem), SMECHBOT_INSTALLATION_ID (optional),
SMECHBOT_ORG (default Smech-Labs), SMECHBOT_STATE, SMECHOS_FEDORA_BASE (default https://src.fedoraproject.org/rpms).",
        env!("CARGO_PKG_VERSION")
    );
}

fn read_list(path: &str) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    Ok(text.lines().map(|l| l.split('#').next().unwrap_or("").trim().to_string()).filter(|l| !l.is_empty()).collect())
}

fn cmd_token() -> Result<(), String> {
    let cfg = token::AppConfig::from_env()?;
    let now = token::now();
    let (_, exp) = token::token(&cfg, now)?;
    println!("GitHub App login works. The installation token is valid for another {} minutes and renews itself.", (exp - now) / 60);
    Ok(())
}

/// git credential helper: answers `get` for github.com with the installation token.
fn cmd_credential(args: &[String]) -> Result<(), String> {
    if args.first().map(|s| s.as_str()) != Some("get") {
        return Ok(()); // store and erase: nothing to remember, the token is minted on demand
    }
    let mut host = String::new();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        if let Some(h) = line.strip_prefix("host=") {
            host = h.to_string();
        }
    }
    if host != "github.com" {
        return Ok(());
    }
    let cfg = token::AppConfig::from_env()?;
    let (t, _) = token::token(&cfg, token::now())?;
    println!("username=x-access-token\npassword={t}");
    Ok(())
}

fn cmd_import(args: &[String]) -> Result<(), String> {
    let mut target = PathBuf::from(".");
    let mut names: Vec<String> = Vec::new();
    let mut branch = "rawhide".to_string();
    let (mut push, mut pause, mut min_free_gb) = (false, 1u64, 6u64);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--target" => target = PathBuf::from(it.next().ok_or("--target needs a directory")?),
            "--list" => names.extend(read_list(it.next().ok_or("--list needs a file")?)?),
            "--branch" => branch = it.next().ok_or("--branch needs a name")?.clone(),
            "--push" => push = true,
            "--min-free-gb" => min_free_gb = it.next().and_then(|s| s.parse().ok()).ok_or("--min-free-gb needs a number")?,
            "--pause" => pause = it.next().and_then(|s| s.parse().ok()).ok_or("--pause needs a number of seconds")?,
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other => names.push(other.to_string()),
        }
    }
    if names.is_empty() {
        return Err("no packages given".to_string());
    }
    if !target.join(".git").exists() {
        return Err(format!("{} is not a git checkout (use --target)", target.display()));
    }
    let target = std::fs::canonicalize(&target).map_err(|e| e.to_string())?;
    let work = std::env::var("SMECHBOT_STATE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/state/smechos-import")).join("clones");
    let cfg = import::Config {
        target: target.clone(),
        work,
        fedora_base: std::env::var("SMECHOS_FEDORA_BASE").unwrap_or_else(|_| "https://src.fedoraproject.org/rpms".to_string()),
        branch,
        author_name: "SmechOS Import Bot".to_string(),
        author_email: "smechlabs@smechlabs.org".to_string(),
    };
    let (mut imported, mut unchanged, mut failed) = (0, 0, Vec::new());
    let min_free = min_free_gb * (1u64 << 30);
    for (i, name) in names.iter().enumerate() {
        let free = util::free_bytes(&target)?;
        if free < min_free {
            println!("\nstopping: only {} MiB free where the target lives (limit {min_free_gb} GB); {} package(s) not imported", free >> 20, names.len() - i);
            return Err("disk space is below the limit".to_string());
        }
        match import::import_one(&cfg, name) {
            Ok(import::Outcome::Imported { commit, files }) => {
                imported += 1;
                println!("{name}: imported {} ({files} files)", &commit[..12.min(commit.len())]);
            }
            Ok(import::Outcome::Unchanged) => {
                unchanged += 1;
                println!("{name}: unchanged");
            }
            Err(e) => {
                println!("{name}: FAILED: {e}");
                failed.push(name.clone());
            }
        }
        if pause > 0 && i + 1 < names.len() {
            std::thread::sleep(std::time::Duration::from_secs(pause));
        }
    }
    println!("\n{imported} imported, {unchanged} unchanged, {} failed", failed.len());
    if push && imported > 0 {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let helper = format!("!'{}' credential", exe.display());
        let branch = util::run(Command::new("git").arg("-C").arg(&target).args(["rev-parse", "--abbrev-ref", "HEAD"]), "git rev-parse")?.trim().to_string();
        util::run(Command::new("git").arg("-C").arg(&target).args(["-c", "credential.helper=", "-c", &format!("credential.helper={helper}"), "push", "origin", &branch]), "git push")?;
        println!("pushed {branch}");
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("failed: {}", failed.join(", "))) }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(|s| s.as_str()) {
        Some("import") => cmd_import(&args[1..]),
        Some("token") => cmd_token(),
        Some("credential") => cmd_credential(&args[1..]),
        Some("-h") | Some("--help") | None => {
            usage();
            Ok(())
        }
        Some(other) => Err(format!("unknown command '{other}'")),
    };
    if let Err(e) = result {
        eprintln!("smechos-import-bot: {e}");
        std::process::exit(1);
    }
}
