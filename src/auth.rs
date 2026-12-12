// Auth against Entra: refresh-token grant with a device-code fallback, no MSAL.
// Own cache file (rust-auth.json); the first run adopts the refresh token from the
// old Node/MSAL cache (token-cache.json), so nobody has to log in again.
use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::OnceLock;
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

fn dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let (new, old) = (home.join(".cache/meetings-manager"), home.join(".cache/meeting-invite"));
    // ponytail: pre-rename installs keep using the old dir so nobody is logged out; drop once everyone has upgraded
    if !new.exists() && old.exists() { old } else { new }
}

// MCP mode: a tool call must fail fast instead of waiting on a device-code login nobody can see.
pub static NON_INTERACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Default)]
struct Store {
    refresh_token: Option<String>,
    access: HashMap<String, (String, i64)>, // scope set -> (token, expires_at)
}

impl Store {
    fn load() -> Store {
        let read = |f: &str| std::fs::read_to_string(dir().join(f)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        if let Some(v) = read("rust-auth.json") {
            let access = v["access"].as_object().into_iter().flatten().filter_map(|(k, a)| Some((k.clone(), (a["token"].as_str()?.to_string(), a["exp"].as_i64()?)))).collect();
            return Store { refresh_token: v["refresh_token"].as_str().map(String::from), access };
        }
        let msal = read("token-cache.json");
        let rt = msal.as_ref().and_then(|m| m["RefreshToken"].as_object()?.values().next()?["secret"].as_str().map(String::from));
        Store { refresh_token: rt, access: HashMap::new() }
    }

    fn save(&self) {
        let access: serde_json::Map<String, Value> = self.access.iter().map(|(k, (t, e))| (k.clone(), json!({"token": t, "exp": e}))).collect();
        let body = json!({"refresh_token": self.refresh_token, "access": access}).to_string();
        let _ = std::fs::create_dir_all(dir());
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(dir().join("rust-auth.json")) {
            let _ = f.write_all(body.as_bytes());
        }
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
    let mut store = Store::load();
    if !force && let Some((t, exp)) = store.access.get(&key) && *exp > now() + 120 {
        return Ok(Acquired { token: t.clone(), scope: key, username: None });
    }
    let scope = format!("{key} offline_access openid profile");
    let mut resp = None;
    if let Some(rt) = &store.refresh_token {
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
    if let Some(rt) = t["refresh_token"].as_str() {
        store.refresh_token = Some(rt.into());
    }
    store.access.insert(key, (token.clone(), now() + t["expires_in"].as_i64().unwrap_or(3000)));
    store.save();
    let username = t["id_token"].as_str().and_then(|j| {
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(j.split('.').nth(1)?).ok()?;
        serde_json::from_slice::<Value>(&claims).ok()?["preferred_username"].as_str().map(String::from)
    });
    Ok(Acquired { token, scope: t["scope"].as_str().unwrap_or_default().to_string(), username })
}

pub fn token(scopes: &[&str]) -> Result<String, String> {
    acquire(scopes, false).map(|a| a.token)
}
