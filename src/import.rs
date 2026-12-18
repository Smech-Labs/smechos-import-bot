//! Importing a Fedora dist-git package into the target repository, unmodified.
//!
//! For each package: shallow-clone `rpms/<name>` on the Fedora branch, copy every tracked file into
//! `<target>/<name>/`, write `FEDORA-COMMIT`, and commit that package alone. An import whose Fedora commit is
//! already recorded is skipped, so running the bot twice changes nothing.

use crate::util;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Files bigger than this are not copied (dist-git keeps sources in the lookaside cache, so there should be none).
const MAX_FILE: u64 = 5 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Config {
    pub target: PathBuf,
    pub work: PathBuf,
    pub fedora_base: String,
    pub branch: String,
    pub author_name: String,
    pub author_email: String,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Imported { commit: String, files: usize },
    Unchanged,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() < 100 && !name.starts_with(['-', '.']) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    util::run(Command::new("git").arg("-C").arg(dir).args(args), &format!("git {}", args.first().unwrap_or(&"")))
}

fn recorded_commit(dest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dest.join("FEDORA-COMMIT")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("commit: ").map(|c| c.trim().to_string()))
}

fn copy_tracked(src: &Path, dest: &Path) -> Result<usize, String> {
    let list = util::run(Command::new("git").arg("-C").arg(src).args(["ls-files", "-z"]), "git ls-files")?;
    let mut n = 0;
    for rel in list.split('\0').filter(|s| !s.is_empty()) {
        // Only dist-git bookkeeping is left out; everything the package ships with is kept as published.
        if rel == ".gitignore" {
            continue;
        }
        let from = src.join(rel);
        let to = dest.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let meta = std::fs::symlink_metadata(&from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&from).map_err(|e| e.to_string())?;
            std::os::unix::fs::symlink(target, &to).map_err(|e| format!("cannot link {}: {e}", to.display()))?;
        } else if meta.len() > MAX_FILE {
            eprintln!("  note: {rel} is {} bytes, not copied", meta.len());
            continue;
        } else {
            std::fs::copy(&from, &to).map_err(|e| format!("cannot copy {rel}: {e}"))?;
        }
        n += 1;
    }
    Ok(n)
}

pub fn import_one(cfg: &Config, name: &str) -> Result<Outcome, String> {
    if !valid_name(name) {
        return Err(format!("'{name}' is not a valid package name"));
    }
    std::fs::create_dir_all(&cfg.work).map_err(|e| format!("cannot create {}: {e}", cfg.work.display()))?;
    let clone = cfg.work.join(name);
    let _ = std::fs::remove_dir_all(&clone);
    let url = format!("{}/{name}.git", cfg.fedora_base.trim_end_matches('/'));
    util::run(
        Command::new("git").args(["clone", "-q", "--depth", "1", "--branch", &cfg.branch, &url]).arg(&clone),
        &format!("cloning {url} (branch {})", cfg.branch),
    )?;
    let commit = git(&clone, &["rev-parse", "HEAD"])?.trim().to_string();
    let dest = cfg.target.join(name);
    if recorded_commit(&dest).as_deref() == Some(commit.as_str()) {
        let _ = std::fs::remove_dir_all(&clone);
        return Ok(Outcome::Unchanged);
    }
    let subject = git(&clone, &["log", "-1", "--format=%s"])?.trim().to_string();
    let committed = git(&clone, &["log", "-1", "--format=%cI"])?.trim().to_string();
    // The recipe directory is replaced as a whole, so files Fedora removed disappear here too.
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    let files = copy_tracked(&clone, &dest)?;
    let record = format!("repository: {}/{name}\nbranch: {}\ncommit: {commit}\ncommitted: {committed}\nsubject: {subject}\n", cfg.fedora_base.trim_end_matches('/'), cfg.branch);
    std::fs::write(dest.join("FEDORA-COMMIT"), record).map_err(|e| e.to_string())?;
    git(&cfg.target, &["add", "-A", "--", name])?;
    let short = &commit[..commit.len().min(12)];
    let msg = format!(
        "{name}: import {short} from Fedora {}\n\n{subject}\n\nImported-from: {}/{name}@{commit}\n\nSigned-off-by: {} <{}>\n",
        cfg.branch, cfg.fedora_base.trim_end_matches('/'), cfg.author_name, cfg.author_email
    );
    let msgfile = cfg.work.join(format!("{name}.msg"));
    std::fs::write(&msgfile, msg).map_err(|e| e.to_string())?;
    let author = format!("{} <{}>", cfg.author_name, cfg.author_email);
    let r = util::run(
        Command::new("git").arg("-C").arg(&cfg.target).args(["-c", &format!("user.name={}", cfg.author_name), "-c", &format!("user.email={}", cfg.author_email), "commit", "-q", "--author", &author, "-F"]).arg(&msgfile),
        "git commit",
    );
    let _ = std::fs::remove_file(&msgfile);
    let _ = std::fs::remove_dir_all(&clone);
    r?;
    Ok(Outcome::Imported { commit, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        util::run(Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]).args(args), "git").unwrap();
    }

    fn setup(tag: &str) -> (Config, PathBuf) {
        let root = std::env::temp_dir().join(format!("smechbot-import-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fedora = root.join("rpms");
        let target = root.join("target");
        std::fs::create_dir_all(&fedora).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        sh(&target, &["init", "-q", "-b", "rolling-testing"]);
        let cfg = Config { target, work: root.join("work"), fedora_base: format!("file://{}", fedora.display()), branch: "rawhide".into(), author_name: "SmechOS Import Bot".into(), author_email: "bot@example.invalid".into() };
        (cfg, fedora)
    }

    fn fedora_pkg(fedora: &Path, name: &str, files: &[(&str, &str)], subject: &str) {
        let d = fedora.join(format!("{name}.git"));
        if !d.exists() {
            std::fs::create_dir_all(&d).unwrap();
            sh(&d, &["init", "-q", "-b", "rawhide"]);
        }
        // Start from an empty tree so a removed file really is removed.
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.file_name() != ".git" {
                let p = e.path();
                if p.is_dir() { std::fs::remove_dir_all(p).unwrap() } else { std::fs::remove_file(p).unwrap() }
            }
        }
        for (f, c) in files {
            std::fs::write(d.join(f), c).unwrap();
        }
        sh(&d, &["add", "-A"]);
        sh(&d, &["commit", "-q", "-m", subject]);
    }

    #[test]
    fn names_are_validated() {
        assert!(valid_name("qt6-qtbase") && valid_name("libstdc++") && valid_name("python3.14"));
        assert!(!valid_name("") && !valid_name("../x") && !valid_name("-rf") && !valid_name("a b") && !valid_name("a/b"));
    }

    #[test]
    fn imports_a_package_unmodified_and_records_the_fedora_commit() {
        let (cfg, fedora) = setup("basic");
        fedora_pkg(&fedora, "hello", &[("hello.spec", "Name: hello\n"), ("sources", "SHA512 (hello-1.tar.gz) = abc\n"), ("fix.patch", "--- a\n+++ b\n"), (".gitignore", "*.tar.gz\n")], "Update to 1.0");
        let out = import_one(&cfg, "hello").unwrap();
        assert!(matches!(out, Outcome::Imported { files: 3, .. }), "{out:?}");
        let d = cfg.target.join("hello");
        assert_eq!(std::fs::read_to_string(d.join("hello.spec")).unwrap(), "Name: hello\n");
        assert!(d.join("fix.patch").exists() && d.join("sources").exists());
        assert!(!d.join(".gitignore").exists());
        let rec = std::fs::read_to_string(d.join("FEDORA-COMMIT")).unwrap();
        assert!(rec.contains("branch: rawhide") && rec.contains("subject: Update to 1.0") && rec.contains("commit: "));
        let log = git(&cfg.target, &["log", "--format=%an|%s|%b"]).unwrap();
        assert!(log.contains("SmechOS Import Bot|hello: import "), "{log}");
        assert!(log.contains("Signed-off-by: SmechOS Import Bot <bot@example.invalid>"));
        assert_eq!(git(&cfg.target, &["status", "--porcelain"]).unwrap().trim(), "");
    }

    #[test]
    fn running_twice_changes_nothing() {
        let (cfg, fedora) = setup("twice");
        fedora_pkg(&fedora, "hello", &[("hello.spec", "Name: hello\n")], "first");
        assert!(matches!(import_one(&cfg, "hello").unwrap(), Outcome::Imported { .. }));
        let before = git(&cfg.target, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(import_one(&cfg, "hello").unwrap(), Outcome::Unchanged);
        assert_eq!(git(&cfg.target, &["rev-parse", "HEAD"]).unwrap(), before);
    }

    #[test]
    fn an_update_replaces_the_directory_and_drops_removed_files() {
        let (cfg, fedora) = setup("update");
        fedora_pkg(&fedora, "hello", &[("hello.spec", "Name: hello\nVersion: 1\n"), ("old.patch", "x")], "v1");
        import_one(&cfg, "hello").unwrap();
        fedora_pkg(&fedora, "hello", &[("hello.spec", "Name: hello\nVersion: 2\n")], "v2");
        assert!(matches!(import_one(&cfg, "hello").unwrap(), Outcome::Imported { .. }));
        let d = cfg.target.join("hello");
        assert!(std::fs::read_to_string(d.join("hello.spec")).unwrap().contains("Version: 2"));
        assert!(!d.join("old.patch").exists());
        assert_eq!(git(&cfg.target, &["rev-list", "--count", "HEAD"]).unwrap().trim(), "2");
    }

    #[test]
    fn a_missing_package_is_an_error_and_leaves_the_repository_alone() {
        let (cfg, _fedora) = setup("missing");
        assert!(import_one(&cfg, "no-such-package").is_err());
        assert!(!cfg.target.join("no-such-package").exists());
    }
}
