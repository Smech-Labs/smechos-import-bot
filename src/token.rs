//! GitHub App authentication.
//!
//! The bot holds the App's private key and nothing else long-lived. To talk to GitHub it signs a short JWT
//! (RS256, valid 9 minutes), exchanges it for an installation token (valid 1 hour), caches that token with
//! its expiry, and mints a new one before the old one runs out. Neither the key nor a token is ever put on a
//! command line or printed.

use crate::util;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Mint a new token when the cached one has less than this many seconds left.
pub const REFRESH_MARGIN: i64 = 600;

#[derive(Clone, Debug)]
pub struct AppConfig {
    pub app_id: String,
    pub installation_id: Option<String>,
    pub key_path: PathBuf,
    pub org: String,
    pub state: PathBuf,
}

impl AppConfig {
    pub fn from_env() -> Result<AppConfig, String> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let home = get("HOME").unwrap_or_else(|| ".".to_string());
        Ok(AppConfig {
            app_id: get("SMECHBOT_APP_ID").ok_or("SMECHBOT_APP_ID is not set (the numeric App ID)")?,
            installation_id: get("SMECHBOT_INSTALLATION_ID"),
            key_path: PathBuf::from(get("SMECHBOT_KEY").ok_or("SMECHBOT_KEY is not set (path of the App's private key, .pem)")?),
            org: get("SMECHBOT_ORG").unwrap_or_else(|| "Smech-Labs".to_string()),
            state: PathBuf::from(get("SMECHBOT_STATE").unwrap_or_else(|| format!("{home}/.local/state/smechos-import"))),
        })
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn b64url(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            out.push(A[(n >> 6) as usize & 63] as char);
        }
        if c.len() > 2 {
            out.push(A[n as usize & 63] as char);
        }
    }
    out
}

/// `YYYY-MM-DDTHH:MM:SSZ` to Unix time.
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    // Days since 1970-01-01 (Howard Hinnant's civil-from-days, inverted).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

/// Value of a top-level string field in a flat JSON object. Enough for GitHub's token response.
pub fn json_str(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let i = text.find(&pat)? + pat.len();
    let rest = text[i..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest.split('"').next()?.to_string())
}

pub fn needs_refresh(expires_at: i64, now: i64) -> bool {
    expires_at - now < REFRESH_MARGIN
}

fn check_key_permissions(key: &Path) -> Result<(), String> {
    let mode = std::fs::metadata(key).map_err(|e| format!("cannot read the App key {}: {e}", key.display()))?.permissions().mode();
    if mode & 0o077 != 0 && std::env::var("SMECHBOT_ALLOW_LOOSE_KEY").is_err() {
        return Err(format!("the App key {} is readable by others (mode {:o}); run: chmod 600 {}", key.display(), mode & 0o777, key.display()));
    }
    Ok(())
}

pub fn make_jwt(cfg: &AppConfig, now: i64) -> Result<String, String> {
    check_key_permissions(&cfg.key_path)?;
    let header = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    // iat is set a minute back to tolerate clock drift; exp stays under GitHub's 10 minute limit.
    let payload = b64url(format!(r#"{{"iat":{},"exp":{},"iss":"{}"}}"#, now - 60, now + 540, cfg.app_id).as_bytes());
    let signing_input = format!("{header}.{payload}");
    let mut cmd = Command::new("openssl");
    cmd.args(["dgst", "-sha256", "-sign"]).arg(&cfg.key_path);
    let sig = util::run_with_input(&mut cmd, signing_input.as_bytes(), "signing the App JWT with openssl")?;
    Ok(format!("{signing_input}.{}", b64url(&sig)))
}

/// Call the GitHub API with a bearer token. The token goes to curl on stdin, never on its command line.
fn api(method: &str, path: &str, bearer: &str) -> Result<String, String> {
    let conf = format!(
        "url = \"https://api.github.com{path}\"\nrequest = \"{method}\"\nheader = \"Authorization: Bearer {bearer}\"\nheader = \"Accept: application/vnd.github+json\"\nheader = \"X-GitHub-Api-Version: 2022-11-28\"\nheader = \"User-Agent: smechos-import-bot\"\nfail-with-body\nsilent\nshow-error\n{}",
        if method == "POST" { "data = \"\"\n" } else { "" }
    );
    let mut cmd = Command::new("curl");
    cmd.args(["-K", "-"]).stderr(Stdio::piped());
    let out = util::run_with_input(&mut cmd, conf.as_bytes(), &format!("GitHub API {method} {path}"))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn installation_id(cfg: &AppConfig, jwt: &str) -> Result<String, String> {
    if let Some(id) = &cfg.installation_id {
        return Ok(id.clone());
    }
    let body = api("GET", &format!("/orgs/{}/installation", cfg.org), jwt)?;
    json_id(&body).ok_or_else(|| format!("the App is not installed on {} (or the response was unexpected)", cfg.org))
}

/// The first numeric `"id"` of a JSON object.
fn json_id(text: &str) -> Option<String> {
    let i = text.find("\"id\"")? + 4;
    let rest = text[i..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { Some(digits) }
}

/// Mint a new installation token: (token, expiry as Unix time).
pub fn mint(cfg: &AppConfig, now: i64) -> Result<(String, i64), String> {
    let jwt = make_jwt(cfg, now)?;
    let id = installation_id(cfg, &jwt)?;
    let body = api("POST", &format!("/app/installations/{id}/access_tokens"), &jwt)?;
    let token = json_str(&body, "token").ok_or("GitHub's answer holds no token")?;
    let exp = json_str(&body, "expires_at").and_then(|e| parse_iso(&e)).ok_or("GitHub's answer holds no valid expires_at")?;
    Ok((token, exp))
}

fn cache_file(cfg: &AppConfig) -> PathBuf {
    cfg.state.join("installation-token")
}

fn read_cache(cfg: &AppConfig) -> Option<(String, i64)> {
    let text = std::fs::read_to_string(cache_file(cfg)).ok()?;
    let mut lines = text.lines();
    let exp = lines.next()?.parse::<i64>().ok()?;
    let token = lines.next()?.to_string();
    if token.is_empty() { None } else { Some((token, exp)) }
}

fn write_cache(cfg: &AppConfig, token: &str, exp: i64) -> Result<(), String> {
    std::fs::create_dir_all(&cfg.state).map_err(|e| format!("cannot create {}: {e}", cfg.state.display()))?;
    let _ = std::fs::set_permissions(&cfg.state, std::fs::Permissions::from_mode(0o700));
    let path = cache_file(cfg);
    let tmp = path.with_extension("new");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::io::Write::write_all(&mut f, format!("{exp}\n{token}\n").as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// A valid installation token: the cached one while it has more than REFRESH_MARGIN left, else a new one.
/// Returns the token and its expiry.
pub fn token(cfg: &AppConfig, now: i64) -> Result<(String, i64), String> {
    if let Some((t, exp)) = read_cache(cfg) {
        if !needs_refresh(exp, now) {
            return Ok((t, exp));
        }
    }
    let (t, exp) = mint(cfg, now)?;
    write_cache(cfg, &t, exp)?;
    Ok((t, exp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_vectors() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(b"foob"), "Zm9vYg");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2000-03-01T00:00:00Z"), Some(951868800));
        assert_eq!(parse_iso("2024-02-29T12:30:15Z"), Some(1709209815));
        assert_eq!(parse_iso("garbage"), None);
    }

    #[test]
    fn json_fields() {
        let body = r#"{"token":"ghs_abc123","expires_at":"2026-12-18T21:00:00Z","permissions":{}}"#;
        assert_eq!(json_str(body, "token").as_deref(), Some("ghs_abc123"));
        assert_eq!(json_str(body, "expires_at").as_deref(), Some("2026-12-18T21:00:00Z"));
        assert_eq!(json_str(body, "missing"), None);
        assert_eq!(json_id(r#"{"id": 4242, "account": {"id": 1}}"#).as_deref(), Some("4242"));
    }

    #[test]
    fn refresh_happens_before_expiry() {
        assert!(!needs_refresh(10_000, 10_000 - 3600));
        assert!(!needs_refresh(10_000, 10_000 - 601));
        assert!(needs_refresh(10_000, 10_000 - 599));
        assert!(needs_refresh(10_000, 10_001));
    }

    fn test_key(dir: &Path) -> PathBuf {
        let key = dir.join("app.pem");
        util::run(Command::new("openssl").args(["genrsa", "-out"]).arg(&key).arg("2048"), "openssl genrsa").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        key
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("smechbot-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn jwt_has_the_right_claims_and_a_valid_signature() {
        let dir = tmpdir("jwt");
        let key = test_key(&dir);
        let cfg = AppConfig { app_id: "12345".into(), installation_id: None, key_path: key.clone(), org: "o".into(), state: dir.clone() };
        let jwt = make_jwt(&cfg, 1_000_000).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], b64url(br#"{"alg":"RS256","typ":"JWT"}"#));
        assert_eq!(parts[1], b64url(br#"{"iat":999940,"exp":1000540,"iss":"12345"}"#));
        // Verify the signature against the public key with openssl.
        let pubkey = dir.join("pub.pem");
        util::run(Command::new("openssl").args(["rsa", "-in"]).arg(&key).args(["-pubout", "-out"]).arg(&pubkey), "openssl rsa").unwrap();
        let std_b64 = parts[2].replace('-', "+").replace('_', "/");
        let padded = format!("{std_b64}{}", "=".repeat((4 - std_b64.len() % 4) % 4));
        let b64file = dir.join("sig.b64");
        std::fs::write(&b64file, padded).unwrap();
        let sigfile = dir.join("sig.bin");
        util::run(Command::new("openssl").args(["base64", "-d", "-A", "-in"]).arg(&b64file).arg("-out").arg(&sigfile), "openssl base64").unwrap();
        let input = dir.join("input.txt");
        std::fs::write(&input, format!("{}.{}", parts[0], parts[1])).unwrap();
        let v = util::run(Command::new("openssl").args(["dgst", "-sha256", "-verify"]).arg(&pubkey).arg("-signature").arg(&sigfile).arg(&input), "openssl verify").unwrap();
        assert!(v.contains("Verified OK"), "{v}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_world_readable_key_is_refused() {
        let dir = tmpdir("perm");
        let key = test_key(&dir);
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        let cfg = AppConfig { app_id: "1".into(), installation_id: None, key_path: key, org: "o".into(), state: dir.clone() };
        assert!(make_jwt(&cfg, 0).unwrap_err().contains("readable by others"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cached_token_is_reused_until_the_margin() {
        let dir = tmpdir("cache");
        let cfg = AppConfig { app_id: "1".into(), installation_id: Some("2".into()), key_path: dir.join("none.pem"), org: "o".into(), state: dir.clone() };
        write_cache(&cfg, "ghs_cached", 100_000).unwrap();
        // Plenty of time left: served from the cache, no key or network needed.
        assert_eq!(token(&cfg, 100_000 - 3000).unwrap(), ("ghs_cached".to_string(), 100_000));
        // Inside the margin: it tries to mint a new one, which fails here because the key does not exist.
        assert!(token(&cfg, 100_000 - 100).is_err());
        let mode = std::fs::metadata(cache_file(&cfg)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }
}
