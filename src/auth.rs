// Auth against Entra: refresh-token grant with a device-code fallback, no MSAL.
// The refresh token is stored in the OS keychain; the first run adopts it from the legacy
// token files (rust-auth.json, token-cache.json) and deletes them.
use base64::Engine;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn env_or(k: &str, d: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or(d.into())
}

fn authority() -> String {
    let tenant = env_or("OUTLOOK_CALENDAR_TENANT_ID", "662f82da-cf45-4bdf-b295-33b083f5d229");
    format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0")
}

fn client_id() -> String {
    env_or("OUTLOOK_CALENDAR_CLIENT_ID", "938a7e17-88d7-4f91-9a5a-a00d0f03729a")
}

// Scopes are requested per command, not all at once: every extra scope is another
// line a tenant admin has to approve, and getSchedule needs only ReadBasic, so
// availability stays under the bar even where ReadWrite is refused.
pub const FREE_BUSY: &[&str] = &["Calendars.ReadBasic", "User.Read"];
pub const WRITE_EVENTS: &[&str] = &["Calendars.ReadWrite", "User.Read"];
pub const PEOPLE: &[&str] = &["People.Read", "User.Read"];
pub const PLACES: &[&str] = &["Place.Read.All", "User.Read"];
pub const DIRECTORY: &[&str] = &["User.ReadBasic.All", "User.Read"];

pub fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| ureq::Agent::config_builder().http_status_as_error(false).build().into())
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

// Legacy token files (current and pre-rename cache dirs). Read once to migrate, then deleted.
fn legacy_files() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default());
    [".cache/meetings-manager", ".cache/meeting-invite"].iter().flat_map(|d| ["rust-auth.json", "token-cache.json"].map(|f| home.join(d).join(f))).collect()
}

// Refresh-token storage. macOS goes through /usr/bin/security with that tool whitelisted on
// the item (-T), so reads never raise a keychain password prompt no matter which build of
// this binary runs (a keyring-crate item is tied to the exact binary that wrote it).
// Windows (Credential Manager) and Linux (Secret Service) use the keyring crate.
#[cfg(target_os = "macos")]
fn kc_get() -> Option<String> {
    let o = std::process::Command::new("security").args(["find-generic-password", "-a", "refresh_token", "-s", "meetings-manager-login", "-w"]).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

#[cfg(target_os = "macos")]
fn kc_set(rt: &str) -> bool {
    // -T only on create: re-passing it on an existing item rewrites its ACL, which needs the
    // keychain password (and fails on a managed login keychain) even though the value updates.
    // ponytail: the token is briefly visible in argv to the same user; same trade-off as keychain-secret.sh
    let mut c = std::process::Command::new("security");
    c.args(["add-generic-password", "-U", "-a", "refresh_token", "-s", "meetings-manager-login"]);
    if kc_get().is_none() {
        c.args(["-T", "/usr/bin/security"]);
    }
    c.args(["-w", rt]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(not(target_os = "macos"))]
fn kc_get() -> Option<String> {
    keyring::Entry::new("meetings-manager-login", "refresh_token").ok()?.get_password().ok()
}

#[cfg(not(target_os = "macos"))]
fn kc_set(rt: &str) -> bool {
    keyring::Entry::new("meetings-manager-login", "refresh_token").and_then(|e| e.set_password(rt)).is_ok()
}

// MCP mode: a tool call must fail fast instead of waiting on a device-code login nobody can see.
pub static NON_INTERACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// The refresh token lives in the OS keychain (macOS Keychain, Windows Credential Manager,
// Secret Service). Access tokens are short-lived and only cached in memory.
fn access_cache() -> &'static Mutex<HashMap<String, (String, i64)>> {
    static C: OnceLock<Mutex<HashMap<String, (String, i64)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn load_refresh_token() -> Option<String> {
    if let Some(rt) = kc_get() {
        return Some(rt);
    }
    // Migration: adopt the token from a legacy file (ours, or the old Node/MSAL cache).
    legacy_files().iter().find_map(|f| {
        let v = serde_json::from_str::<Value>(&std::fs::read_to_string(f).ok()?).ok()?;
        let rt = v["refresh_token"].as_str().or_else(|| v["RefreshToken"].as_object()?.values().next()?["secret"].as_str());
        rt.map(String::from)
    })
}

fn save_refresh_token(rt: &str) {
    if kc_set(rt) {
        legacy_files().iter().for_each(|f| drop(std::fs::remove_file(f)));
    } else {
        eprintln!("warning: could not save the login to the OS keychain; you will be asked to log in again next time");
    }
}

fn post_form(url: &str, form: &[(&str, &str)]) -> Result<(u16, Value), String> {
    let mut r = agent().post(url).send_form(form.iter().copied()).map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    Ok((status, r.body_mut().read_json().unwrap_or(Value::Null)))
}

fn device_login(scope: &str) -> Result<Value, String> {
    if NON_INTERACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Not signed in to Microsoft 365. Ask the user to run `meetings-manager login` in a terminal, then retry.".into());
    }
    let (st, d) = post_form(&format!("{}/devicecode", authority()), &[("client_id", &client_id()), ("scope", scope)])?;
    if st != 200 {
        return Err(format!("device code request failed: {}", d["error_description"].as_str().unwrap_or("unknown error")));
    }
    eprintln!("{}", d["message"].as_str().unwrap_or_default());
    let mut interval = d["interval"].as_u64().unwrap_or(5);
    let deadline = now() + d["expires_in"].as_i64().unwrap_or(900);
    while now() < deadline {
        std::thread::sleep(Duration::from_secs(interval));
        let (st, t) = post_form(
            &format!("{}/token", authority()),
            &[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("client_id", &client_id()), ("device_code", d["device_code"].as_str().unwrap_or_default())],
        )?;
        if st == 200 {
            return Ok(t);
        }
        match t["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            _ => return Err(t["error_description"].as_str().unwrap_or("login failed").to_string()),
        }
    }
    Err("device code expired".into())
}

pub struct Acquired {
    pub token: String,
    pub scope: String,
    pub username: Option<String>,
}

/// `force` skips the access-token cache (the `login` command wants the granted scopes).
pub fn acquire(scopes: &[&str], force: bool) -> Result<Acquired, String> {
    let key = scopes.join(" ");
    if !force && let Some((t, exp)) = access_cache().lock().unwrap().get(&key) && *exp > now() + 120 {
        return Ok(Acquired { token: t.clone(), scope: key, username: None });
    }
    let refresh_token = load_refresh_token();
    let scope = format!("{key} offline_access openid profile");
    let mut resp = None;
    if let Some(rt) = &refresh_token {
        let (st, t) = post_form(&format!("{}/token", authority()), &[("grant_type", "refresh_token"), ("client_id", &client_id()), ("refresh_token", rt), ("scope", &scope)])?;
        if st == 200 {
            resp = Some(t);
        }
    }
    let t = match resp {
        Some(t) => t,
        None => device_login(&scope)?,
    };
    let token = t["access_token"].as_str().ok_or("Failed to acquire access token")?.to_string();
    if let Some(rt) = t["refresh_token"].as_str().or(refresh_token.as_deref()) {
        save_refresh_token(rt);
    }
    access_cache().lock().unwrap().insert(key, (token.clone(), now() + t["expires_in"].as_i64().unwrap_or(3000)));
    let username = t["id_token"].as_str().and_then(|j| {
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(j.split('.').nth(1)?).ok()?;
        serde_json::from_slice::<Value>(&claims).ok()?["preferred_username"].as_str().map(String::from)
    });
    Ok(Acquired { token, scope: t["scope"].as_str().unwrap_or_default().to_string(), username })
}

pub fn token(scopes: &[&str]) -> Result<String, String> {
    acquire(scopes, false).map(|a| a.token)
}
