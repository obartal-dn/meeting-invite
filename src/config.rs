// Remembered choices, in ~/.config/meetings-manager/config.json (best effort: failures are ignored).
use serde_json::Value;
use std::path::PathBuf;

fn path() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let (new, old) = (home.join(".config/meetings-manager/config.json"), home.join(".config/meeting-invite/config.json"));
    // ponytail: pre-rename installs keep using the old file; drop once everyone has upgraded
    if !new.exists() && old.exists() { old } else { new }
}

fn load() -> Value {
    std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

/// Building used for room booking.
pub fn building() -> Option<String> {
    load()["building"].as_str().map(String::from)
}

/// Preferred floor (None = any).
pub fn floor() -> Option<i64> {
    load()["floor"].as_i64()
}

/// Room ids never to book.
pub fn excluded() -> Vec<String> {
    load()["excluded_rooms"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
}

pub fn set_excluded(ids: &[String]) { set("excluded_rooms", ids.into()) }

pub fn set_building(name: &str) { set("building", name.into()) }

pub fn set_floor(f: Option<i64>) { set("floor", f.map_or(Value::Null, Value::from)) }

fn set(key: &str, val: Value) {
    let mut v = load();
    if !v.is_object() { v = serde_json::json!({}); }
    v[key] = val;
    let p = path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = std::fs::write(p, v.to_string());
}
