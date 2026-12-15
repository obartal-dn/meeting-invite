// Microsoft Graph calls and contact resolution.
use crate::auth;
use serde_json::Value;

/// Percent-encode like URLSearchParams (space becomes '+').
pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn graph(method: &str, path: &str, body: Option<Value>, scopes: &[&str]) -> Result<Value, String> {
    graph_h(method, path, body, scopes, None)
}

/// `graph` with an optional Prefer header (e.g. plain-text event bodies).
fn graph_h(method: &str, path: &str, body: Option<Value>, scopes: &[&str], prefer: Option<&str>) -> Result<Value, String> {
    // paging hands back absolute @odata.nextLink URLs
    let url = if path.starts_with("https://") { path.to_string() } else { format!("https://graph.microsoft.com/v1.0{path}") };
    let bearer = format!("Bearer {}", auth::token(scopes)?);
    let a = auth::agent();
    let res = match (method, body) {
        ("GET", _) => {
            let r = a.get(&url).header("Authorization", &bearer).header("ConsistencyLevel", "eventual");
            if let Some(p) = prefer { r.header("Prefer", p).call() } else { r.call() }
        }
        (m, Some(b)) => {
            let r = if m == "PATCH" { a.patch(&url) } else { a.post(&url) }.header("Authorization", &bearer);
            if let Some(p) = prefer { r.header("Prefer", p).send_json(b) } else { r.send_json(b) }
        }
        _ => a.post(&url).header("Authorization", &bearer).send_empty(),
    };
    let mut res = res.map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    let text = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
    if status >= 400 {
        return Err(format!("Graph {method} {path} → {status}: {text}"));
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub name: String,
    pub email: String,
    pub title: String,
}

impl Candidate {
    pub fn show(&self) -> String {
        let t = if self.title.is_empty() { String::new() } else { format!(" - {}", self.title) };
        format!("{} <{}>{t}", self.name, self.email)
    }
}

fn parse_people(v: &Value) -> Vec<Candidate> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for p in v["value"].as_array().into_iter().flatten() {
        let email = p["scoredEmailAddresses"][0]["address"].as_str().or(p["emailAddresses"][0]["address"].as_str());
        let Some(email) = email else { continue };
        if !seen.insert(email.to_lowercase()) {
            continue;
        }
        let title = ["jobTitle", "department"].iter().filter_map(|k| p[k].as_str()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        out.push(Candidate { name: p["displayName"].as_str().unwrap_or(email).into(), email: email.into(), title });
    }
    out
}

// /me/people is ranked by how much you interact with each person, so the first
// hit is usually the right one even when the name is ambiguous.
pub fn search_people(name: &str) -> Result<Vec<Candidate>, String> {
    let q = enc(name).replace('+', "%20");
    let ranked = parse_people(&graph("GET", &format!("/me/people?$search=%22{q}%22&$top=10"), None, auth::PEOPLE)?);
    let all = merge(ranked, search_directory(name));
    // an exact display-name match wins over longer names that merely contain it
    let exact: Vec<Candidate> = all.iter().filter(|c| c.name.eq_ignore_ascii_case(name.trim())).cloned().collect();
    Ok(if exact.len() == 1 { exact } else { all })
}

/// Your top contacts, ranked by how much you interact with them.
pub fn all_people() -> Result<Vec<Candidate>, String> {
    Ok(parse_people(&graph("GET", "/me/people?$top=500", None, auth::PEOPLE)?))
}

/// Directory users (name + email) matching `name`, via User.ReadBasic.All.
fn search_directory(name: &str) -> Vec<Candidate> {
    let q = enc(name).replace('+', "%20").replace("%22", "");
    let path = format!("/users?$search=%22displayName:{q}%22%20OR%20%22mail:{q}%22&$select=displayName,mail&$top=10");
    graph("GET", &path, None, auth::DIRECTORY).map(|v| parse_users(&v)).unwrap_or_default()
}

fn parse_users(v: &Value) -> Vec<Candidate> {
    v["value"].as_array().into_iter().flatten()
        .filter_map(|u| Some(Candidate { name: u["displayName"].as_str()?.into(), email: u["mail"].as_str().filter(|m| !m.is_empty())?.into(), title: String::new() }))
        .collect()
}

/// The whole company directory (name + email), all pages.
pub fn directory() -> Result<Vec<Candidate>, String> {
    let mut out = vec![];
    let mut next = "/users?$select=displayName,mail&$top=999".to_string();
    loop {
        let v = graph("GET", &next, None, auth::DIRECTORY)?;
        out.extend(parse_users(&v));
        match v["@odata.nextLink"].as_str() {
            Some(n) => next = n.to_string(),
            None => return Ok(out),
        }
    }
}

/// `first` keeps its order and wins on duplicate emails; `rest` is appended.
pub fn merge(first: Vec<Candidate>, rest: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = std::collections::HashSet::new();
    first.into_iter().chain(rest).filter(|c| seen.insert(c.email.to_lowercase())).collect()
}

pub fn my_email() -> Result<String, String> {
    let me = graph("GET", "/me", None, auth::FREE_BUSY)?;
    me["mail"].as_str().or(me["userPrincipalName"].as_str()).map(String::from).ok_or("no mailbox address".into())
}

pub const AMBIGUOUS: &str = "Multiple contacts";

pub fn resolve_email(entry: &str) -> Result<String, String> {
    if entry.contains('@') {
        return Ok(entry.into());
    }
    let found = search_people(entry)?;
    match found.len() {
        0 => Err(format!("No contact found matching '{entry}'.")),
        1 => Ok(found[0].email.clone()),
        _ => Err(format!("{AMBIGUOUS} match '{entry}':\n{}", found.iter().map(|c| format!("  {}", c.show())).collect::<Vec<_>>().join("\n"))),
    }
}

/// Comma-separated list where each entry is an email or a name to resolve.
/// Sequential on purpose: a first run may need a device-code login.
pub fn resolve_all(list: &str) -> Result<Vec<String>, String> {
    list.split(',').map(str::trim).filter(|s| !s.is_empty()).map(resolve_email).collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Repeat {
    Daily,
    Weekly,
    Biweekly,
    Monthly,
}

impl Repeat {
    pub const ALL: [Repeat; 4] = [Repeat::Daily, Repeat::Weekly, Repeat::Biweekly, Repeat::Monthly];
    pub fn parse(s: &str) -> Result<Repeat, String> {
        Self::ALL.into_iter().find(|r| r.label() == s.trim().to_lowercase()).ok_or(format!("Invalid repeat '{s}', expected daily|weekly|biweekly|monthly"))
    }
    pub fn label(self) -> &'static str {
        match self { Repeat::Daily => "daily", Repeat::Weekly => "weekly", Repeat::Biweekly => "biweekly", Repeat::Monthly => "monthly" }
    }
}

#[derive(Clone, PartialEq)]
pub enum Until {
    Never,
    Count(u32),
    On(chrono::NaiveDate),
}

impl Until {
    /// "" = never, "10" = 10 occurrences, "YYYY-MM-DD" = until that day.
    pub fn parse(s: &str) -> Result<Until, String> {
        let s = s.trim();
        if s.is_empty() { return Ok(Until::Never); }
        if let Ok(n) = s.parse::<u32>() { return if n > 0 { Ok(Until::Count(n)) } else { Err("count must be at least 1".into()) }; }
        chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map(Until::On).map_err(|_| format!("Invalid end '{s}', expected a count or YYYY-MM-DD"))
    }
}

#[derive(Clone, PartialEq)]
pub struct Recurrence {
    pub repeat: Repeat,
    pub until: Until,
}

/// Outlook refuses a repeat that runs past 6 months, so "never" ends 6 months minus a day out
/// (counted from the start, and never later than the same cap counted from today).
fn never_end(start: chrono::NaiveDate, today: chrono::NaiveDate) -> chrono::NaiveDate {
    let cap = |d: chrono::NaiveDate| d.checked_add_months(chrono::Months::new(6)).unwrap_or(d) - chrono::Duration::days(1);
    cap(start).min(cap(today)).max(start)
}

impl Recurrence {
    pub fn describe(&self) -> String {
        let end = match &self.until { Until::Never => "6 months (Outlook's limit)".into(), Until::Count(n) => format!("{n} times"), Until::On(d) => format!("until {d}") };
        format!("{}, {end}", self.repeat.label())
    }

    fn json(&self, start: chrono::NaiveDate) -> Value {
        let day = start.format("%A").to_string().to_lowercase();
        let nth = ["first", "second", "third", "fourth", "last"][((chrono::Datelike::day(&start) - 1) / 7).min(4) as usize];
        let pattern = match self.repeat {
            Repeat::Daily => serde_json::json!({"type": "daily", "interval": 1}),
            Repeat::Weekly => serde_json::json!({"type": "weekly", "interval": 1, "daysOfWeek": [day]}),
            Repeat::Biweekly => serde_json::json!({"type": "weekly", "interval": 2, "daysOfWeek": [day]}),
            // same weekday of the month as the start: 1st-4th occurrence, or "last" for the 5th
            Repeat::Monthly => serde_json::json!({"type": "relativeMonthly", "interval": 1, "daysOfWeek": [day], "index": nth}),
        };
        let sd = start.to_string();
        let range = match &self.until {
            Until::Never => serde_json::json!({"type": "endDate", "startDate": sd, "endDate": never_end(start, crate::slots::local_now().0).to_string()}),
            Until::Count(n) => serde_json::json!({"type": "numbered", "startDate": sd, "numberOfOccurrences": n}),
            Until::On(d) => serde_json::json!({"type": "endDate", "startDate": sd, "endDate": d.to_string()}),
        };
        serde_json::json!({"pattern": pattern, "range": range})
    }
}

pub struct NewEvent {
    pub title: String,
    pub start: chrono::NaiveDateTime,
    pub end: chrono::NaiveDateTime,
    pub attendees: Vec<String>,
    pub location: Option<String>,
    pub body: Option<String>,
    pub recurrence: Option<Recurrence>,
    pub teams: bool,
    pub room: Option<Room>,
    pub teams_off: bool, // PATCH only: turn the Teams meeting off
    pub keep_people: bool, // PATCH only: leave the attendee list alone (keeps optional attendees as they are)
}

/// The event as Graph wants it. `patch` always sends the attendee list (so removals stick); a location
/// of Some("") with no room clears the location.
pub fn event_json(e: &NewEvent, patch: bool) -> Value {
    let tz = crate::slots::tz_name();
    let mut ev = serde_json::json!({
        "subject": e.title,
        "start": {"dateTime": crate::slots::iso(e.start), "timeZone": tz},
        "end": {"dateTime": crate::slots::iso(e.end), "timeZone": tz},
    });
    if !e.keep_people && (patch || !e.attendees.is_empty()) {
        ev["attendees"] = e.attendees.iter().map(|a| serde_json::json!({"emailAddress": {"address": a}, "type": "required"})).collect();
    }
    if let Some(r) = &e.room {
        if !e.keep_people {
            let a = ev["attendees"].as_array_mut().map(std::mem::take).unwrap_or_default();
            ev["attendees"] = a.into_iter().chain([serde_json::json!({"emailAddress": {"address": r.email, "name": r.name}, "type": "resource"})]).collect();
        }
        ev["location"] = serde_json::json!({"displayName": r.name, "locationEmailAddress": r.email});
    } else if let Some(l) = &e.location {
        ev["location"] = serde_json::json!({"displayName": l});
    }
    if let Some(b) = &e.body {
        ev["body"] = serde_json::json!({"contentType": "text", "content": b});
    }
    if e.teams {
        ev["isOnlineMeeting"] = true.into();
        ev["onlineMeetingProvider"] = "teamsForBusiness".into();
    }
    if e.teams_off && !e.teams { ev["isOnlineMeeting"] = false.into(); }
    if let Some(r) = &e.recurrence {
        ev["recurrence"] = r.json(e.start.date());
    }
    ev
}

/// POST /me/events. Graph mails the invitations the moment the event exists.
pub fn create_event(e: &NewEvent) -> Result<Value, String> {
    graph("POST", "/me/events", Some(event_json(e, false)), auth::WRITE_EVENTS)
}

/// PATCH /me/events/{id}: an occurrence id edits that occurrence, a series master id the whole series.
/// Graph mails the updates to the attendees.
pub fn update_event(id: &str, e: &NewEvent) -> Result<Value, String> {
    graph("PATCH", &format!("/me/events/{id}"), Some(event_json(e, true)), auth::WRITE_EVENTS)
}

/// An existing event of yours, as the TUI edits it.
#[derive(Clone)]
pub struct Meeting {
    pub id: String,
    pub subject: String,
    pub start: chrono::NaiveDateTime, // local
    pub end: chrono::NaiveDateTime,
    pub attendees: Vec<Candidate>, // without you and without the room
    pub room: Option<(String, String)>, // (email, name)
    pub teams: bool,
    pub recurrence: Option<Recurrence>, // series master only, when the pattern is one the TUI knows
    pub custom_rule: bool, // series master whose pattern the TUI cannot express
    pub series: bool, // the series master itself
    pub master: Option<String>, // series master id, for occurrences
    pub mine: bool, // you are the organizer
    pub organizer: String, // organizer's display name (or address)
    pub body: String, // plain text
}

/// What a Meeting needs from Graph, as a $select.
const MEETING_FIELDS: &str = "id,subject,start,end,attendees,location,body,isOnlineMeeting,recurrence,type,seriesMasterId,isOrganizer,organizer,isAllDay,isCancelled";
const PLAIN_BODY: &str = "outlook.body-content-type=\"text\"";

fn parse_recurrence(v: &Value) -> Option<Recurrence> {
    let (p, r) = (&v["pattern"], &v["range"]);
    let one_day = p["daysOfWeek"].as_array().is_some_and(|d| d.len() == 1);
    let repeat = match (p["type"].as_str()?, p["interval"].as_i64()?) {
        ("daily", 1) => Repeat::Daily,
        ("weekly", 1) if one_day => Repeat::Weekly,
        ("weekly", 2) if one_day => Repeat::Biweekly,
        ("relativeMonthly", 1) => Repeat::Monthly,
        _ => return None,
    };
    let until = match r["type"].as_str()? {
        "noEnd" => Until::Never,
        "numbered" => Until::Count(r["numberOfOccurrences"].as_u64()? as u32),
        _ => Until::On(chrono::NaiveDate::parse_from_str(r["endDate"].as_str()?, "%Y-%m-%d").ok()?),
    };
    Some(Recurrence { repeat, until })
}

fn parse_meeting(v: &Value) -> Option<Meeting> {
    if v["isAllDay"].as_bool() == Some(true) || v["isCancelled"].as_bool() == Some(true) { return None; }
    let att = |a: &Value| (a["emailAddress"]["address"].as_str().unwrap_or_default().to_string(), a["emailAddress"]["name"].as_str().unwrap_or_default().to_string());
    let all = v["attendees"].as_array().map(Vec::as_slice).unwrap_or_default();
    // the room: a resource attendee, else the location's mailbox
    let room = all.iter().find(|a| a["type"] == "resource").map(att)
        .or_else(|| v["location"]["locationEmailAddress"].as_str().filter(|e| !e.is_empty()).map(|e| (e.to_string(), v["location"]["displayName"].as_str().unwrap_or_default().to_string())));
    let attendees = all.iter().filter(|a| a["type"] != "resource").map(att)
        .filter(|(e, _)| !e.is_empty() && room.as_ref().is_none_or(|r| !r.0.eq_ignore_ascii_case(e)))
        .map(|(email, name)| Candidate { name: if name.is_empty() { email.clone() } else { name }, email, title: String::new() }).collect();
    let rule = &v["recurrence"];
    let recurrence = parse_recurrence(rule);
    Some(Meeting {
        id: v["id"].as_str()?.into(), subject: v["subject"].as_str().unwrap_or_default().into(),
        start: local_dt(&v["start"])?, end: local_dt(&v["end"])?, attendees, room,
        teams: v["isOnlineMeeting"].as_bool() == Some(true),
        custom_rule: rule.is_object() && recurrence.is_none(), recurrence,
        series: v["type"] == "seriesMaster", master: v["seriesMasterId"].as_str().map(String::from),
        mine: v["isOrganizer"].as_bool() == Some(true),
        organizer: ["name", "address"].iter().filter_map(|k| v["organizer"]["emailAddress"][*k].as_str()).find(|s| !s.is_empty()).unwrap_or_default().to_string(),
        body: v["body"]["content"].as_str().unwrap_or_default().replace('\r', "").trim().to_string(),
    })
}

/// Your meetings around [first, last] (local days), organizer or not.
pub fn my_meetings(first: chrono::NaiveDate, last: chrono::NaiveDate) -> Result<Vec<Meeting>, String> {
    // the window is in UTC: widen it by a day each side and let the caller match on local time
    let (a, b) = (first - chrono::Duration::days(1), last + chrono::Duration::days(2));
    let mut next = format!("/me/calendarView?startDateTime={a}T00:00:00Z&endDateTime={b}T00:00:00Z&$select={MEETING_FIELDS}&$top=100");
    let mut out = vec![];
    loop {
        let v = graph_h("GET", &next, None, auth::WRITE_EVENTS, Some(PLAIN_BODY))?;
        out.extend(v["value"].as_array().into_iter().flatten().filter_map(parse_meeting));
        match v["@odata.nextLink"].as_str() {
            Some(n) => next = n.to_string(),
            None => return Ok(out),
        }
    }
}

/// One event by id (the series master of an occurrence).
pub fn meeting(id: &str) -> Result<Meeting, String> {
    parse_meeting(&graph_h("GET", &format!("/me/events/{id}?$select={MEETING_FIELDS}"), None, auth::WRITE_EVENTS, Some(PLAIN_BODY))?).ok_or("could not read that meeting".into())
}

/// The meeting being edited, so its own busy time is not counted as a conflict.
#[derive(Clone)]
pub struct Own {
    pub subject: String,
    pub start: chrono::NaiveDateTime,
    pub end: chrono::NaiveDateTime,
    pub emails: Vec<String>, // schedules the meeting sits in: you, its attendees, its room
    pub room: Option<String>, // the room's email: its items often carry the organizer's name, not the subject
}

impl Meeting {
    pub fn own(&self, me: &str) -> Own {
        let emails = std::iter::once(me.to_string()).chain(self.attendees.iter().map(|a| a.email.clone())).chain(self.room.iter().map(|r| r.0.clone())).collect();
        Own { subject: self.subject.clone(), start: self.start, end: self.end, emails, room: self.room.as_ref().map(|r| r.0.clone()) }
    }
}

#[derive(Clone, Debug)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub email: String,
    pub seats: u32,
    pub building: Option<String>,
    pub floor: Option<i64>,
}

/// Building/floor for rooms where the tenant leaves them unset, keyed by Graph room id.
/// A value here wins over Graph's; a room missing from the file uses Graph's data.
const ROOM_OVERRIDES: &str = include_str!("rooms.json");

/// All rooms in the tenant, with the overrides applied.
pub fn all_rooms() -> Result<Vec<Room>, String> {
    let v = graph("GET", "/places/microsoft.graph.room?$top=999", None, auth::PLACES)?;
    let over: Value = serde_json::from_str(ROOM_OVERRIDES).unwrap_or(Value::Null);
    Ok(v["value"].as_array().into_iter().flatten().filter_map(|r| {
        let o = &over[r["id"].as_str().unwrap_or_default()];
        let building = o["building"].as_str().or(r["building"].as_str()).filter(|b| !b.is_empty()).map(String::from);
        Some(Room {
            id: r["id"].as_str()?.into(), name: r["displayName"].as_str()?.into(), email: r["emailAddress"].as_str()?.into(), seats: r["capacity"].as_u64()? as u32,
            building, floor: o["floor"].as_i64().or(r["floorNumber"].as_i64()),
        })
    }).collect())
}

/// Rooms in `building` that seat at least `seats`, minus the excluded room ids.
pub fn fitting(rooms: Vec<Room>, building: &str, seats: u32, excluded: &[String]) -> Vec<Room> {
    rooms.into_iter().filter(|r| r.building.as_deref() == Some(building) && r.seats >= seats && !excluded.contains(&r.id)).collect()
}

/// Booking order: preferred floor first (a preference, not a filter), then smallest.
pub fn by_preference(rooms: &mut [Room], floor: Option<i64>) {
    rooms.sort_by_key(|r| (floor.is_some() && r.floor != floor, r.seats));
}

/// A specific room by id, if it is free for [start, end) (not counting the edited meeting's own booking).
pub fn check_room(id: &str, start: chrono::NaiveDateTime, end: chrono::NaiveDateTime, own: Option<&Own>) -> Result<Room, String> {
    let room = all_rooms()?.into_iter().find(|r| r.id == id).ok_or("the chosen room no longer exists")?;
    if free_for(std::slice::from_ref(&room.email), start, end, own)?[0] { Ok(room) } else { Err(format!("{} is busy at that time", room.name)) }
}

/// [start, end) widened to whole SLOTs: getSchedule rejects a window shorter than its slot (a 25-minute meeting).
fn slot_window(start: chrono::NaiveDateTime, end: chrono::NaiveDateTime) -> (chrono::NaiveDateTime, chrono::NaiveDateTime) {
    let slot = crate::slots::SLOT as i64;
    let down = |t: chrono::NaiveDateTime| t.date().and_hms_opt(0, 0, 0).unwrap() + chrono::Duration::minutes((t - t.date().and_hms_opt(0, 0, 0).unwrap()).num_minutes().div_euclid(slot) * slot);
    let (a, b) = (down(start), down(end));
    (a, if b < end { b + chrono::Duration::minutes(slot) } else { b })
}

/// For each schedule (a room or person email): free in every SLOT that [start, end) touches, not counting `own`'s booking.
pub fn free_for(emails: &[String], start: chrono::NaiveDateTime, end: chrono::NaiveDateTime, own: Option<&Own>) -> Result<Vec<bool>, String> {
    if emails.is_empty() { return Ok(vec![]); }
    let (a, b) = slot_window(start, end);
    let sched = get_schedule(emails, &crate::slots::iso(a), &crate::slots::iso(b))?;
    Ok((0..emails.len()).map(|i| view_of(&sched["value"][i], a, own).iter().all(|&c| c == '0')).collect())
}

/// The free fitting room for [start, end): preferred floor first (a preference, not a filter), then smallest.
pub fn pick_room(building: &str, seats: u32, floor: Option<i64>, excluded: &[String], start: chrono::NaiveDateTime, end: chrono::NaiveDateTime, own: Option<&Own>) -> Result<Room, String> {
    let mut rooms = fitting(all_rooms()?, building, seats, excluded);
    if rooms.is_empty() { return Err(format!("no room in {building} seats {seats}")); }
    by_preference(&mut rooms, floor);
    let free = free_for(&rooms.iter().map(|r| r.email.clone()).collect::<Vec<_>>(), start, end, own)?;
    rooms.into_iter().zip(free).find(|(_, f)| *f).map(|(r, _)| r).ok_or_else(|| "no room is free at that time".into())
}

/// Per day: the "any of these rooms" view (a slot is free ('0') if some room is, else busy ('2')) and each room's own view.
pub fn room_views(rooms: &[Room], days: &[chrono::NaiveDate], win: (u32, u32), own: Option<&Own>) -> Result<Vec<(chrono::NaiveDate, (String, String, Vec<String>), Vec<(String, String)>)>, String> {
    let slots = ((win.1 - win.0) / crate::slots::SLOT) as usize;
    let per_day = if rooms.is_empty() { days.iter().map(|&d| (d, vec![])).collect() } else {
        range_views(&rooms.iter().map(|r| r.email.clone()).collect::<Vec<_>>(), days, win, own)?
    };
    Ok(per_day.into_iter().map(|(d, views)| {
        let view: String = (0..slots).map(|i| if views.iter().any(|(_, v, _)| v.chars().nth(i) == Some('0')) { '0' } else { '2' }).collect();
        (d, ("room".to_string(), view, vec![String::new(); slots]), views.into_iter().map(|(id, v, _)| (id, v)).collect())
    }).collect())
}

/// getSchedule for `schedules` over [start, end) (naive local wall-clock).
pub fn get_schedule(schedules: &[String], start: &str, end: &str) -> Result<Value, String> {
    let tz = crate::slots::tz_name();
    graph(
        "POST",
        "/me/calendar/getSchedule",
        Some(serde_json::json!({
            "schedules": schedules,
            "startTime": {"dateTime": start, "timeZone": tz},
            "endTime": {"dateTime": end, "timeZone": tz},
            "availabilityViewInterval": crate::slots::SLOT,
        })),
        auth::FREE_BUSY,
    )
}

/// Local wall-clock time of a Graph dateTimeTimeZone ("UTC" values are converted to the local zone).
fn local_dt(v: &Value) -> Option<chrono::NaiveDateTime> {
    let dt = chrono::NaiveDateTime::parse_from_str(v["dateTime"].as_str()?.get(..19)?, "%Y-%m-%dT%H:%M:%S").ok()?;
    if v["timeZone"].as_str() != Some("UTC") { return Some(dt); }
    Some(dt.and_utc().with_timezone(&crate::slots::tz_name().parse::<chrono_tz::Tz>().ok()?).naive_local())
}

/// One schedule's availabilityView (slots counted from `origin`). Slots covered by the edited meeting are
/// recomputed from the other items, so a meeting never conflicts with itself: free unless something else sits there.
fn view_of(v: &Value, origin: chrono::NaiveDateTime, own: Option<&Own>) -> Vec<char> {
    let mut view: Vec<char> = v["availabilityView"].as_str().unwrap_or_default().chars().collect();
    let Some(o) = own.filter(|o| o.emails.iter().any(|e| e.eq_ignore_ascii_case(v["scheduleId"].as_str().unwrap_or_default()))) else { return view };
    let items: Vec<_> = v["scheduleItems"].as_array().into_iter().flatten().filter_map(|it| Some((local_dt(&it["start"])?, local_dt(&it["end"])?, it["subject"].as_str().unwrap_or_default(), it["status"].as_str().unwrap_or("busy")))).collect();
    let sid = v["scheduleId"].as_str().unwrap_or_default();
    let is_room = o.room.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(sid));
    let same_time = |it: &(chrono::NaiveDateTime, chrono::NaiveDateTime, &str, &str)| it.0 == o.start && it.1 == o.end;
    // an attendee's copy may hide the subject; the times then identify it, but only when exactly one item
    // fits (two would mean a real second booking). A room's items often carry the organizer's name: times only.
    let blank = items.iter().filter(|it| same_time(it) && it.2.is_empty()).count();
    let is_own = |it: &(chrono::NaiveDateTime, chrono::NaiveDateTime, &str, &str)| same_time(it) && (is_room || it.2 == o.subject || (it.2.is_empty() && blank == 1));
    let slot = crate::slots::SLOT as i64;
    let idx = |t: chrono::NaiveDateTime| (t - origin).num_minutes().div_euclid(slot);
    for i in idx(o.start).max(0)..(idx(o.end - chrono::Duration::minutes(1)) + 1).min(view.len() as i64) {
        let (a, b) = (origin + chrono::Duration::minutes(i * slot), origin + chrono::Duration::minutes((i + 1) * slot));
        // worst status of the remaining items in this slot: oof > busy > tentative > working elsewhere > free
        let rank = |c: char| "04123".find(c).unwrap_or(0);
        view[i as usize] = items.iter().filter(|it| !is_own(it) && it.0 < b && it.1 > a)
            .map(|it| match it.3 { "tentative" => '1', "busy" => '2', "oof" => '3', "workingElsewhere" => '4', _ => '0' })
            .max_by_key(|&c| rank(c)).unwrap_or('0');
    }
    view
}

/// One title per SLOT from `first` midnight, taken from getSchedule's scheduleItems ("" = no title
/// known: free, or an opaque busy block whose subject Graph hides).
fn slot_titles(sched: &Value, first: chrono::NaiveDate, slots: usize) -> Vec<String> {
    let mut out = vec![String::new(); slots];
    let origin = first.and_hms_opt(0, 0, 0).unwrap();
    let idx = |t: chrono::NaiveDateTime| (t - origin).num_minutes().div_euclid(crate::slots::SLOT as i64);
    for it in sched["scheduleItems"].as_array().into_iter().flatten() {
        let (Some(subject), Some(s), Some(e)) = (it["subject"].as_str().filter(|s| !s.is_empty()), local_dt(&it["start"]), local_dt(&it["end"])) else { continue };
        for i in idx(s).max(0)..(idx(e - chrono::Duration::minutes(1)) + 1).min(slots as i64) {
            out[i as usize] = subject.into();
        }
    }
    out
}

/// One getSchedule call for the whole span (parallel per-day calls get throttled with
/// 429), sliced into each day's working window. Result: (day, [(schedule, view, titles per slot)]).
pub fn range_views(schedules: &[String], days: &[chrono::NaiveDate], win: (u32, u32), own: Option<&Own>) -> Result<Vec<(chrono::NaiveDate, Vec<(String, String, Vec<String>)>)>, String> {
    use crate::slots::SLOT;
    let (first, last) = (*days.first().ok_or("no days")?, *days.last().ok_or("no days")?);
    let r = get_schedule(schedules, &format!("{first}T00:00:00"), &format!("{}T00:00:00", last + chrono::Duration::days(1)))?;
    let per_day = 24 * 60 / SLOT as usize;
    let (a, b) = ((win.0 / SLOT) as usize, (win.1 / SLOT) as usize);
    let total = ((last - first).num_days() as usize + 1) * per_day;
    Ok(days.iter().map(|&d| {
        let off = (d - first).num_days() as usize * per_day;
        let views = r["value"].as_array().into_iter().flatten().map(|v| {
            let full = view_of(v, first.and_hms_opt(0, 0, 0).unwrap(), own);
            let slice: String = full.get(off + a..(off + b).min(full.len())).unwrap_or_default().iter().collect();
            let titles = slot_titles(v, first, total).get(off + a..off + b).unwrap_or_default().to_vec();
            (v["scheduleId"].as_str().unwrap_or_default().to_string(), slice, titles)
        }).collect();
        (d, views)
    }).collect())
}

/// Default subject for a meeting with exactly one other person.
pub fn default_title(chosen: &[Candidate]) -> Option<String> {
    match chosen { [c] => Some(format!("1x1 - {}/Vitaly", c.name)), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_default() {
        let c = |n: &str| Candidate { name: n.into(), email: String::new(), title: String::new() };
        assert_eq!(default_title(&[c("Dana Levi")]).as_deref(), Some("1x1 - Dana Levi/Vitaly"));
        assert!(default_title(&[]).is_none() && default_title(&[c("a"), c("b")]).is_none());
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let s = serde_json::json!({"scheduleItems": [
            {"subject": "Standup", "start": {"dateTime": "2026-12-07T09:30:00.0000000", "timeZone": "Asia/Jerusalem"}, "end": {"dateTime": "2026-12-07T10:30:00.0000000", "timeZone": "Asia/Jerusalem"}},
            {"subject": "", "start": {"dateTime": "2026-12-07T11:00:00.0000000", "timeZone": "Asia/Jerusalem"}, "end": {"dateTime": "2026-12-07T11:30:00.0000000", "timeZone": "Asia/Jerusalem"}}]});
        let t = slot_titles(&s, d, 48);
        assert_eq!((t[19].as_str(), t[20].as_str(), t[21].as_str(), t[22].as_str()), ("Standup", "Standup", "", ""));
    }

    fn at(h: u32, m: u32) -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(h, m, 0).unwrap()
    }

    fn event(room: Option<Room>) -> NewEvent {
        NewEvent { title: "Sync".into(), start: at(11, 0), end: at(11, 30), attendees: vec!["a@x".into()], location: None, body: None, recurrence: None, teams: false, room, keep_people: false, teams_off: false }
    }

    #[test]
    fn patch_payload() {
        let room = Room { id: "r1".into(), name: "Big".into(), email: "big@x".into(), seats: 8, building: None, floor: None };
        let j = event_json(&event(Some(room)), true);
        assert_eq!((j["subject"].as_str(), j["start"]["dateTime"].as_str()), (Some("Sync"), Some("2026-12-07T11:00:00")));
        assert_eq!((j["attendees"][0]["type"].as_str(), j["attendees"][1]["type"].as_str(), j["attendees"][1]["emailAddress"]["address"].as_str()), (Some("required"), Some("resource"), Some("big@x")));
        assert_eq!(j["location"]["locationEmailAddress"], "big@x");
        // an occurrence edit carries no recurrence, no body and no Teams switch unless asked for
        assert!(j["recurrence"].is_null() && j["body"].is_null() && j["isOnlineMeeting"].is_null());
        // a series edit carries the rule, anchored on the new first day
        let mut ev = event(None);
        ev.recurrence = Some(Recurrence { repeat: Repeat::Weekly, until: Until::Count(4) });
        ev.teams = true;
        ev.body = Some("notes".into());
        let j = event_json(&ev, true);
        assert_eq!((j["recurrence"]["pattern"]["type"].as_str(), j["recurrence"]["range"]["startDate"].as_str()), (Some("weekly"), Some("2026-12-07")));
        assert_eq!((j["isOnlineMeeting"].as_bool(), j["body"]["content"].as_str()), (Some(true), Some("notes")));
        // room switched off: the attendee list has no resource and the location is cleared
        let mut ev = event(None);
        ev.location = Some(String::new());
        let j = event_json(&ev, true);
        assert_eq!((j["attendees"].as_array().map(Vec::len), j["location"]["displayName"].as_str()), (Some(1), Some("")));
        // untouched people and room: no attendee list at all, so optional attendees stay optional
        let mut keep = event(None);
        keep.keep_people = true;
        assert!(event_json(&keep, true)["attendees"].is_null());
        // a PATCH sends the (possibly empty) attendee list so removals stick; a create leaves it out
        ev.attendees.clear();
        assert_eq!(event_json(&ev, true)["attendees"].as_array().map(Vec::len), Some(0));
        assert!(event_json(&ev, false)["attendees"].is_null());
    }

    /// update_meeting moving a meeting that has a room: people and room untouched, so no attendee list goes out
    /// (the room stays booked as a resource), but the location still names the room.
    #[test]
    fn moved_meeting_keeps_its_room() {
        let room = Room { id: String::new(), name: "Rotem (F9-4P)".into(), email: "rotem@x".into(), seats: 0, building: None, floor: None };
        let mut ev = event(Some(room));
        ev.keep_people = true;
        ev.start = at(16, 0);
        ev.end = at(16, 30);
        let j = event_json(&ev, true);
        assert!(j["attendees"].is_null());
        assert_eq!((j["location"]["displayName"].as_str(), j["location"]["locationEmailAddress"].as_str()), (Some("Rotem (F9-4P)"), Some("rotem@x")));
        assert_eq!((j["start"]["dateTime"].as_str(), j["end"]["dateTime"].as_str()), (Some("2026-12-07T16:00:00"), Some("2026-12-07T16:30:00")));
    }

    #[test]
    fn reads_a_meeting() {
        let v = serde_json::json!({"id": "E1", "subject": "Sync", "isOrganizer": true, "isOnlineMeeting": true, "type": "seriesMaster",
            "start": {"dateTime": "2026-12-07T11:00:00.0000000", "timeZone": "Asia/Jerusalem"}, "end": {"dateTime": "2026-12-07T11:30:00.0000000", "timeZone": "Asia/Jerusalem"},
            "attendees": [{"type": "required", "emailAddress": {"address": "dana@x", "name": "Dana"}}, {"type": "resource", "emailAddress": {"address": "big@x", "name": "Big"}}],
            "location": {"displayName": "Big", "locationEmailAddress": "big@x"}, "body": {"content": "hi\r\n"},
            "recurrence": {"pattern": {"type": "weekly", "interval": 2, "daysOfWeek": ["monday"]}, "range": {"type": "numbered", "numberOfOccurrences": 6}}});
        let m = parse_meeting(&v).unwrap();
        assert_eq!((m.id.as_str(), m.series, m.mine, m.teams, m.body.as_str()), ("E1", true, true, true, "hi"));
        assert_eq!((m.attendees.len(), m.attendees[0].email.as_str(), m.room.as_ref().map(|r| r.0.as_str())), (1, "dana@x", Some("big@x")));
        assert!(m.recurrence.is_some_and(|r| r.repeat == Repeat::Biweekly && r.until == Until::Count(6)) && !m.custom_rule);
        let mut odd = v.clone();
        odd["recurrence"]["pattern"]["daysOfWeek"] = serde_json::json!(["monday", "friday"]);
        assert!(parse_meeting(&odd).is_some_and(|m| m.custom_rule && m.recurrence.is_none()));
        assert!(parse_meeting(&serde_json::json!({"id": "x", "isAllDay": true})).is_none());
    }

    #[test]
    fn own_meeting_is_not_a_conflict() {
        // view from 11:00: Sync 11:00-12:00, someone's tentative item 11:30-12:00, another busy item 12:00-12:30
        let item = |s: &str, a: u32, b: u32, st: &str| serde_json::json!({"subject": s, "status": st,
            "start": {"dateTime": format!("2026-12-07T{:02}:{:02}:00.0000000", a / 60, a % 60), "timeZone": "Asia/Jerusalem"},
            "end": {"dateTime": format!("2026-12-07T{:02}:{:02}:00.0000000", b / 60, b % 60), "timeZone": "Asia/Jerusalem"}});
        let sched = serde_json::json!({"scheduleId": "me@x", "availabilityView": "2220",
            "scheduleItems": [item("Sync", 660, 720, "busy"), item("Other", 690, 720, "tentative"), item("Lunch", 720, 750, "busy")]});
        let own = Meeting { id: "E1".into(), subject: "Sync".into(), start: at(11, 0), end: at(12, 0), attendees: vec![], room: Some(("big@x".into(), "Big".into())), teams: false, recurrence: None, custom_rule: false, series: false, master: None, mine: true, organizer: String::new(), body: String::new() }.own("me@x");
        assert_eq!(own.emails, ["me@x", "big@x"]);
        let free = |v: Vec<char>| v.into_iter().collect::<String>();
        assert_eq!(free(view_of(&sched, at(11, 0), Some(&own))), "0120"); // own slot freed, the tentative item stays, the lunch is outside it
        assert_eq!(free(view_of(&sched, at(11, 0), None)), "2220"); // not editing: unchanged
        let mut other = sched.clone();
        other["scheduleId"] = "dana@x".into(); // someone outside the meeting is left alone
        assert_eq!(free(view_of(&other, at(11, 0), Some(&own))), "2220");
        // an attendee's copy with a hidden subject is recognised by its times
        let mut hidden = sched.clone();
        hidden["scheduleId"] = "me@x".into();
        hidden["scheduleItems"] = serde_json::json!([item("", 660, 720, "busy")]);
        hidden["availabilityView"] = "2200".into();
        assert_eq!(free(view_of(&hidden, at(11, 0), Some(&own))), "0000");
        // two hidden items at the same times: one may be a real double booking, so the slot stays busy
        let mut twice = hidden.clone();
        twice["scheduleId"] = "me@x".into();
        twice["scheduleItems"] = serde_json::json!([item("", 660, 720, "busy"), item("", 660, 720, "busy")]);
        assert_eq!(free(view_of(&twice, at(11, 0), Some(&own))), "2200");
        // the room's own schedule matches on times only (its items carry the organizer's name)
        let mut room = hidden.clone();
        room["scheduleId"] = "BIG@x".into();
        room["scheduleItems"] = serde_json::json!([item("Vitaly", 660, 720, "busy")]);
        assert_eq!(free(view_of(&room, at(11, 0), Some(&own))), "0000");
        let mut dana = room.clone();
        dana["scheduleId"] = "me@x".into(); // the same item in a person's schedule is somebody else's booking
        assert_eq!(free(view_of(&dana, at(11, 0), Some(&own))), "2200");
    }

    #[test]
    fn teams_off_is_sent() {
        let mut ev = event(None);
        assert!(event_json(&ev, true)["isOnlineMeeting"].is_null());
        ev.teams_off = true;
        assert_eq!(event_json(&ev, true)["isOnlineMeeting"].as_bool(), Some(false));
    }

    #[test]
    fn recurrence_json() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 11, 26).unwrap(); // a Thursday
        let r = Recurrence { repeat: Repeat::Biweekly, until: Until::Count(5) }.json(d);
        assert_eq!(r["pattern"]["interval"], 2);
        assert_eq!(r["pattern"]["daysOfWeek"][0], "thursday");
        assert_eq!(r["range"]["numberOfOccurrences"], 5);
        let ymd = |y, m, d| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(never_end(ymd(2026, 12, 9), ymd(2026, 12, 9)), ymd(2027, 6, 8)); // the date in Outlook's rejection: before 9 June
        assert_eq!(never_end(ymd(2027, 1, 5), ymd(2026, 12, 9)), ymd(2027, 6, 8)); // later start: still capped from today
        assert_eq!(never_end(ymd(2026, 12, 1), ymd(2026, 12, 9)), ymd(2027, 5, 31)); // earlier start: capped from the start
        let m = Recurrence { repeat: Repeat::Monthly, until: Until::Never }.json(chrono::NaiveDate::from_ymd_opt(2026, 12, 13).unwrap());
        assert_eq!(m["range"]["type"], "endDate");
        assert_eq!((m["pattern"]["index"].as_str(), m["pattern"]["daysOfWeek"][0].as_str()), (Some("second"), Some("sunday")));
        assert!(Until::parse("2026-12-31").is_ok() && Until::parse("0").is_err() && Until::parse("x").is_err());
        assert!(Until::parse("").unwrap() == Until::Never);
    }
}

#[cfg(test)]
mod room_tests {
    #[test]
    fn slot_window_covers_whole_slots() {
        let at = |h, m| chrono::NaiveDate::from_ymd_opt(2026, 12, 17).unwrap().and_hms_opt(h, m, 0).unwrap();
        assert_eq!(super::slot_window(at(13, 35), at(14, 0)), (at(13, 30), at(14, 0))); // 25 min: widened to its slot
        assert_eq!(super::slot_window(at(11, 0), at(11, 30)), (at(11, 0), at(11, 30))); // aligned: unchanged
        assert_eq!(super::slot_window(at(16, 5), at(16, 30)), (at(16, 0), at(16, 30)));
        assert_eq!(super::slot_window(at(9, 10), at(10, 40)), (at(9, 0), at(11, 0))); // both ends spill over
    }

    #[test]
    fn overrides_file_parses() {
        let v: serde_json::Value = serde_json::from_str(super::ROOM_OVERRIDES).unwrap();
        assert!(v.as_object().unwrap().values().any(|r| r["building"] == "RAANANA" && r["floor"] == 9));
    }
}
