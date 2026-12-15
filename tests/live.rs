// Live checks against the signed-in Microsoft 365 account: read-only calls and dry runs only, never an invite
// or an update (Mcp::call_safe refuses a sending tool without dry_run). Ignored by default; run them with
// `./qa.sh live` after `meetings-manager login` (one at a time: parallel servers hit Graph's 429 MailboxConcurrency
// limit). They read your real calendar, so they skip (pass with a note)
// where the data they need is missing, e.g. no meeting you organize in the next two weeks.
mod common;
use common::*;
use serde_json::{Value, json};

fn day(offset: i64) -> String { (chrono::Local::now().date_naive() + chrono::Duration::days(offset)).to_string() }

fn json_of(text: &str) -> Value { serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}")) }

/// The signed-in user's meetings for the next two weeks, or a panic that says how to sign in.
fn meetings(m: &mut Mcp) -> Vec<Value> {
    let (err, text) = m.call_safe("list_meetings", json!({"from": day(0), "to": day(14)}));
    assert!(!err, "list_meetings failed (signed in? run `meetings-manager login`): {text}");
    json_of(&text).as_array().cloned().unwrap()
}

#[test]
#[ignore = "live: needs `meetings-manager login`"]
fn lists_meetings_with_ids() {
    let mut m = Mcp::start();
    for x in meetings(&mut m) {
        assert!(x["id"].as_str().is_some_and(|s| !s.is_empty()) && x["start"].is_string() && x["end"].is_string(), "{x}");
    }
}

#[test]
#[ignore = "live: needs `meetings-manager login`"]
fn resolves_and_finds_slots_with_a_colleague() {
    let mut m = Mcp::start();
    let people: Vec<(String, String)> = meetings(&mut m).iter().flat_map(|x| x["attendees"].as_array().cloned().unwrap_or_default())
        .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["email"].as_str()?.to_lowercase()))).collect();
    let Some((_, any)) = people.first().cloned() else {
        eprintln!("skip: no meeting with attendees in the next two weeks");
        return;
    };
    // free_slots always lists you first: that gives your address, and so your organization's domain
    let (err, text) = m.call_safe("free_slots", json!({"attendees": any, "days": 3}));
    assert!(!err, "{text}");
    let v = json_of(&text);
    assert!(v["all"].is_array() && v["top"].is_array(), "{v}");
    assert!(v["attendees"].as_array().is_some_and(|a| a.len() == 2), "you plus the colleague: {v}");
    let me = v["attendees"][0].as_str().unwrap().to_lowercase();
    let domain = me.split('@').nth(1).unwrap().to_string();
    // a colleague in your organization with a real display name: resolve_person searches by name, not address
    let Some((name, email)) = people.into_iter().find(|(n, e)| *e != me && e.ends_with(&format!("@{domain}")) && !n.contains('@')) else {
        eprintln!("skip: no named colleague at {domain} in the next two weeks");
        return;
    };
    let (err, text) = m.call_safe("resolve_person", json!({"name": name}));
    assert!(!err, "{text}");
    let found = json_of(&text);
    assert!(found.as_array().is_some_and(|a| a.iter().any(|c| c["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(&email)))), "{name} did not resolve to {email}: {found}");
}

#[test]
#[ignore = "live: needs `meetings-manager login` and a room building (TUI, P)"]
fn finds_and_books_a_room_on_a_dry_run() {
    let mut m = Mcp::start();
    let start = format!("{} 18:00", day(7));
    let (err, text) = m.call_safe("find_rooms", json!({"start_time": start, "seats": 2}));
    if err && text.contains("No building") { eprintln!("skip: {text}"); return; }
    assert!(!err, "{text}");
    let v = json_of(&text);
    assert!(v["rooms"].is_array(), "{v}");
    if !v["rooms"].as_array().unwrap().iter().any(|r| r["free"] == true) { eprintln!("skip: no free room at {start}"); return; }
    let (err, text) = m.call_safe("schedule_meeting", json!({"title": "qa dry run", "start_time": start, "duration": "30", "room": true, "dry_run": true}));
    assert!(!err, "{text}");
    let v = json_of(&text);
    assert_eq!(v["created"], false);
    assert!(v["room"]["email"].is_string(), "the dry run names the room it would book: {v}");
}

#[test]
#[ignore = "live: needs `meetings-manager login`"]
fn update_dry_runs_on_a_meeting_you_organize() {
    let mut m = Mcp::start();
    let Some(x) = meetings(&mut m).into_iter().find(|x| x["mine"] == true) else {
        eprintln!("skip: no meeting you organize in the next two weeks");
        return;
    };
    let id = x["id"].as_str().unwrap();
    let (err, text) = m.call_safe("update_meeting", json!({"id": id, "dry_run": true}));
    assert!(err && text.contains("Nothing to change"), "{text}");
    let (err, text) = m.call_safe("update_meeting", json!({"id": id, "title": format!("{} (qa)", x["subject"].as_str().unwrap_or_default()), "dry_run": true}));
    assert!(!err, "{text}");
    let v = json_of(&text);
    assert_eq!(v["updated"], false);
    assert!(v["changes"].as_array().is_some_and(|c| c.iter().any(|c| c.as_str().unwrap_or_default().starts_with("subject:"))), "{v}");
}

#[test]
#[ignore = "live: needs `meetings-manager login`"]
fn editing_someone_elses_meeting_is_refused() {
    let mut m = Mcp::start();
    let Some(x) = meetings(&mut m).into_iter().find(|x| x["mine"] == false) else {
        eprintln!("skip: no meeting organized by someone else in the next two weeks");
        return;
    };
    let (err, text) = m.call_safe("update_meeting", json!({"id": x["id"], "title": "x", "dry_run": true}));
    assert!(err && text.contains("Only the organizer"), "{text}");
}
