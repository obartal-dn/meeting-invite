// meetings-manager - Outlook/Microsoft 365 calendar CLI.
//   meetings-manager               the TUI (pick people, see availability, send the invite)
//   meetings-manager <command>     availability | schedule | resolve | free-slots | compose | login | mcp
// Build: ./build.sh (installs ~/hq/bin/meetings-manager).
mod auth;
mod config;
mod graph;
mod mcp;
mod slots;
mod tui;

use chrono::NaiveDate;
use clap::{Args, Parser, Subcommand};
use graph::{Candidate, NewEvent, Recurrence, Repeat, Until, resolve_all, resolve_email};
use slots::*;

#[derive(Parser)]
#[command(name = "meetings-manager", about = "Outlook/Microsoft 365 calendar CLI", version, disable_version_flag = true)]
struct Cli {
    /// Print version
    #[arg(short = 'v', long = "version", action = clap::ArgAction::Version)]
    _version: Option<bool>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Args)]
struct ScheduleArgs {
    /// Meeting subject
    #[arg(long)]
    title: String,
    /// Start time, format: YYYY-MM-DD HH:MM
    #[arg(long)]
    start_time: String,
    /// Duration, minutes or HH:MM
    #[arg(long)]
    duration: String,
    /// comma-separated emails or names
    #[arg(long)]
    attendees: Option<String>,
    /// Location / meeting room
    #[arg(long)]
    location: Option<String>,
    /// Invitation body
    #[arg(long)]
    body: Option<String>,
    /// Read the invitation body from a file, or "-" for stdin
    #[arg(long, conflicts_with = "body")]
    body_file: Option<String>,
    /// Recurrence: daily | weekly | biweekly | monthly (weekly/biweekly use the start weekday)
    #[arg(long)]
    repeat: Option<String>,
    /// End the series after N occurrences
    #[arg(long, requires = "repeat", conflicts_with = "until")]
    count: Option<u32>,
    /// End the series on this date, YYYY-MM-DD
    #[arg(long, requires = "repeat")]
    until: Option<String>,
    /// Do not attach a Teams meeting link (one is added by default)
    #[arg(long)]
    no_teams: bool,
    /// Book a free meeting room in your saved building (set it with P in the TUI): preferred floor first, then the smallest that fits. A series is checked on its first occurrence only
    #[arg(long)]
    room: bool,
    /// Book this specific room (an id from `rooms`); fails if it is busy
    #[arg(long, conflicts_with = "room")]
    room_id: Option<String>,
    /// Resolve everything and print what would be created, without creating or inviting
    #[arg(long)]
    dry_run: bool,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct UpdateArgs {
    /// Meeting id (from list_meetings / the TUI). An occurrence id changes that one date only
    #[arg(long)]
    id: String,
    /// Change the whole series the occurrence belongs to (only the time of day of --start-time is used)
    #[arg(long)]
    series: bool,
    /// New subject
    #[arg(long)]
    title: Option<String>,
    /// New start time, YYYY-MM-DD HH:MM (the length stays unless --duration is given)
    #[arg(long)]
    start_time: Option<String>,
    /// New duration, minutes or HH:MM
    #[arg(long)]
    duration: Option<String>,
    /// Replace the attendee list: comma-separated emails or names
    #[arg(long)]
    attendees: Option<String>,
    /// Replace the description (plain text; the Teams join text in the old one is dropped, the Teams link stays)
    #[arg(long)]
    body: Option<String>,
    /// Add a Teams link (removing one is not supported)
    #[arg(long)]
    teams: bool,
    /// Book a free room in your saved building (replaces the current room)
    #[arg(long)]
    room: bool,
    /// Book this specific room (an id from `rooms`; replaces the current room)
    #[arg(long, conflicts_with = "room")]
    room_id: Option<String>,
    /// Remove the room
    #[arg(long, conflicts_with_all = ["room", "room_id"])]
    no_room: bool,
    /// Report what would change, without updating or emailing anyone
    #[arg(long)]
    dry_run: bool,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check a contact's availability in a time window
    Availability {
        /// Start time, format: YYYY-MM-DD HH:MM
        #[arg(long)]
        start_time: String,
        /// End time, format: YYYY-MM-DD HH:MM
        #[arg(long)]
        end_time: String,
        /// Contact display name (fuzzy)
        #[arg(long)]
        name: Option<String>,
        /// Contact email address
        #[arg(long)]
        email: Option<String>,
        /// Print the raw schedule entry as JSON
        #[arg(long)]
        json: bool,
    },
    /// Create a calendar event on your own calendar. With --attendees it becomes a meeting and Graph sends the invitations immediately (use --dry-run to preview).
    Schedule(ScheduleArgs),
    /// List contacts matching a name, best match first
    Resolve {
        /// display name (fuzzy)
        name: String,
        /// Print candidates as JSON [{name,email,title}]
        #[arg(long)]
        json: bool,
    },
    /// Find and rank mutually-free meeting slots across upcoming workdays (Sun-Thu). You are always included.
    FreeSlots {
        /// comma-separated emails or names
        #[arg(long)]
        attendees: String,
        /// Meeting length, minutes or HH:MM
        #[arg(long, default_value = "30")]
        duration: String,
        /// First day to scan, YYYY-MM-DD (default: today)
        #[arg(long)]
        from: Option<String>,
        /// Number of workdays to scan
        #[arg(long, default_value_t = 5)]
        days: usize,
        /// Working hours, local
        #[arg(long, default_value = "09:00-19:00")]
        window: String,
        /// How many ranked picks to print
        #[arg(long, default_value_t = 3)]
        top: usize,
        /// Print machine-readable JSON with ISO start/end times usable by `schedule`
        #[arg(long)]
        json: bool,
    },
    /// Build an Outlook Web compose link with the invite prefilled. Nothing is sent - the user clicks Send in the browser.
    Compose {
        #[arg(long)]
        title: String,
        /// Start time, format: YYYY-MM-DD HH:MM
        #[arg(long)]
        start_time: String,
        /// Duration, minutes or HH:MM
        #[arg(long, default_value = "30")]
        duration: String,
        /// comma-separated emails or names
        #[arg(long)]
        attendees: Option<String>,
        /// Location / meeting room
        #[arg(long)]
        location: Option<String>,
        /// Invitation body
        #[arg(long)]
        body: Option<String>,
        /// Print the link without opening the browser
        #[arg(long)]
        no_open: bool,
    },
    /// Change a meeting you organize (time, people, subject, description, Teams, room). Graph emails the update to the attendees (use --dry-run to preview).
    Update(UpdateArgs),
    /// List the rooms in your saved building that fit, best first, and whether each is free
    Rooms {
        /// Start time, format: YYYY-MM-DD HH:MM
        #[arg(long)]
        start_time: String,
        /// Duration, minutes or HH:MM
        #[arg(long, default_value = "30")]
        duration: String,
        /// People the room must seat, you included
        #[arg(long, default_value_t = 2)]
        seats: u32,
        /// Print the rooms as JSON
        #[arg(long)]
        json: bool,
    },
    /// Run an MCP server over stdio (tools: resolve_person, availability, free_slots, schedule_meeting, list_meetings, find_rooms, update_meeting)
    Mcp,
    /// Acquire a token for an explicit scope set. Use it to find which scope trips admin consent: start with the never-gated pair, then add one.
    Login {
        /// comma-separated scopes
        #[arg(long, default_value = "User.Read,offline_access,Calendars.ReadBasic,Calendars.ReadWrite,People.Read,User.ReadBasic.All,Place.Read.All")]
        scopes: String,
    },
}

fn main() {
    let cli = Cli::parse();
    let r = match cli.cmd {
        None => tui::run(),
        Some(c) => run(c),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        // 2 = ambiguous name, the message lists the candidates; retry with an email
        std::process::exit(if e.starts_with(graph::AMBIGUOUS) { 2 } else { 1 });
    }
}

fn run(c: Cmd) -> Result<(), String> {
    match c {
        Cmd::Availability { start_time, end_time, name, email, json } => availability(&start_time, &end_time, name, email, json),
        Cmd::Schedule(a) => schedule(a),
        Cmd::Resolve { name, json } => {
            let found = graph::search_people(&name)?;
            if json {
                let v: Vec<_> = found.iter().map(|c| serde_json::json!({"name": c.name, "email": c.email, "title": c.title})).collect();
                println!("{}", serde_json::Value::Array(v));
                return Ok(());
            }
            if found.is_empty() {
                return Err(format!("No contact found matching '{name}'."));
            }
            found.iter().for_each(|c: &Candidate| println!("{}", c.show()));
            Ok(())
        }
        Cmd::FreeSlots { attendees, duration, from, days, window, top, json } => free_slots(&attendees, &duration, from, days, &window, top, json),
        Cmd::Compose { title, start_time, duration, attendees, location, body, no_open } => compose(&title, &start_time, &duration, attendees, location, body, no_open),
        Cmd::Update(a) => update(a),
        Cmd::Rooms { start_time, duration, seats, json } => {
            let v = rooms_json(&start_time, &duration, seats)?;
            if json {
                println!("{v}");
                return Ok(());
            }
            println!("Rooms in {} for {seats}, {} - {} ({}):", v["building"].as_str().unwrap_or_default(), v["start"].as_str().unwrap_or_default().replace('T', " "), v["end"].as_str().unwrap_or_default().replace('T', " "), tz_name());
            for r in v["rooms"].as_array().into_iter().flatten() {
                let floor = r["floor"].as_i64().map(|f| format!("floor {f}")).unwrap_or("floor ?".into());
                println!("  {} {:<28} {:>3} seats  {floor:<9}  {}", if r["free"] == true { "free" } else { "busy" }, r["name"].as_str().unwrap_or_default(), r["seats"], r["id"].as_str().unwrap_or_default());
            }
            Ok(())
        }
        Cmd::Mcp => mcp::run(),
        Cmd::Login { scopes } => {
            let req: Vec<&str> = scopes.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
            let a = auth::acquire(&req, true)?;
            println!("Signed in as: {}", a.username.as_deref().unwrap_or("?"));
            println!("Requested:    {}", req.join(", "));
            // Granted can be a subset - the tenant may quietly withhold a scope.
            println!("Granted:      {}", if a.scope.is_empty() { "(none)" } else { &a.scope });
            Ok(())
        }
    }
}

/// (email, start, end, getSchedule entry) for one contact (name or email) in a window.
fn availability_entry(start: &str, end: &str, who: &str) -> Result<(String, String, String, serde_json::Value), String> {
    let email = resolve_email(who)?;
    let (start, end) = (iso(parse_datetime(start)?), iso(parse_datetime(end)?));
    let r = graph::get_schedule(&[email.clone()], &start, &end)?;
    let entry = r["value"].get(0).ok_or(format!("No schedule returned for {email}."))?.clone();
    Ok((email, start, end, entry))
}

fn availability(start: &str, end: &str, name: Option<String>, email: Option<String>, json: bool) -> Result<(), String> {
    let who = email.or(name).ok_or("Provide --name or --email.")?;
    let (email, start, end, entry) = availability_entry(start, end, &who)?;
    if json {
        println!("{entry}");
        return Ok(());
    }
    println!("Contact: {email}");
    println!("Window:  {} → {} ({})", start.replace('T', " "), end.replace('T', " "), tz_name());
    println!("Availability (30-min slots, 0=free 1=tentative 2=busy 3=oof 4=working-elsewhere):");
    println!("  {}", entry["availabilityView"].as_str().unwrap_or_default());
    match entry["scheduleItems"].as_array().filter(|a| !a.is_empty()) {
        Some(items) => {
            println!("\nBusy items:");
            for i in items {
                let subject = i["subject"].as_str().map(|s| format!(" — {s}")).unwrap_or_default();
                println!("  [{}] {} → {}{subject}", i["status"].as_str().unwrap_or("?"), i["start"]["dateTime"].as_str().unwrap_or("?"), i["end"]["dateTime"].as_str().unwrap_or("?"));
            }
        }
        None => println!("\nNo busy items in window."),
    }
    Ok(())
}

/// Resolve the args and (unless dry_run) create the event; Graph sends invitations at once.
fn create_from_args(a: &ScheduleArgs) -> Result<(NewEvent, serde_json::Value), String> {
    let start = parse_datetime(&a.start_time)?;
    let end = add_minutes(start, parse_duration(&a.duration)?);
    let to = resolve_all(a.attendees.as_deref().unwrap_or_default())?;
    let body = match a.body_file.as_deref() {
        Some("-") => Some(std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?),
        Some(f) => Some(std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?),
        None => a.body.clone(),
    };
    let recurrence = match &a.repeat {
        Some(r) => Some(Recurrence {
            repeat: Repeat::parse(r)?,
            until: match (a.count, &a.until) {
                (Some(n), _) => Until::parse(&n.to_string())?,
                (_, Some(u)) => Until::parse(u).and_then(|u| if matches!(u, Until::On(_)) { Ok(u) } else { Err("--until expects YYYY-MM-DD".into()) })?,
                _ => Until::Never,
            },
        }),
        None => None,
    };
    let mut ev = NewEvent { title: a.title.clone(), start, end, attendees: to, location: a.location.clone(), body, recurrence, teams: !a.no_teams, room: None, keep_people: false, teams_off: false };
    // picked here, also on a dry run, so the preview names the room that will be booked
    if a.room || a.room_id.is_some() {
        ev.room = Some(book_room(ev.attendees.len() as u32 + 1, a.room_id.as_deref(), start, end, None)?);
    }
    let r = if a.dry_run { serde_json::Value::Null } else { graph::create_event(&ev)? };
    Ok((ev, r))
}

/// The building saved by the TUI's room setup.
fn saved_building() -> Result<String, String> {
    config::building().ok_or_else(|| "No building is set for rooms: run `meetings-manager`, press P to choose the building and floor, then retry.".into())
}

/// A room for [start, end): `id` if it is free, else the best free one in the saved building
/// (preferred floor first, then the smallest that seats `seats`, minus the excluded rooms).
fn book_room(seats: u32, id: Option<&str>, start: chrono::NaiveDateTime, end: chrono::NaiveDateTime, own: Option<&graph::Own>) -> Result<graph::Room, String> {
    match id {
        Some(id) => graph::check_room(id, start, end, own),
        None => graph::pick_room(&saved_building()?, seats, config::floor(), &config::excluded(), start, end, own),
    }
}

fn room_json(r: &graph::Room) -> serde_json::Value {
    serde_json::json!({"id": r.id, "name": r.name, "email": r.email, "seats": r.seats, "floor": r.floor})
}

/// The fitting rooms of the saved building for a slot, best first, each marked free or busy.
fn rooms_json(start: &str, duration: &str, seats: u32) -> Result<serde_json::Value, String> {
    let start = parse_datetime(start)?;
    let end = add_minutes(start, parse_duration(duration)?);
    let building = saved_building()?;
    let mut rooms = graph::fitting(graph::all_rooms()?, &building, seats, &config::excluded());
    graph::by_preference(&mut rooms, config::floor());
    let free = graph::free_for(&rooms.iter().map(|r| r.email.clone()).collect::<Vec<_>>(), start, end, None)?;
    let list: Vec<_> = rooms.iter().zip(free).map(|(r, f)| { let mut v = room_json(r); v["free"] = f.into(); v }).collect();
    Ok(serde_json::json!({"building": building, "preferred_floor": config::floor(), "seats": seats, "start": iso(start), "end": iso(end), "timezone": tz_name(), "rooms": list}))
}

fn schedule_json(ev: &NewEvent, r: &serde_json::Value, dry_run: bool) -> serde_json::Value {
    serde_json::json!({
        "created": !dry_run, "title": ev.title, "start": iso(ev.start), "end": iso(ev.end), "timezone": tz_name(),
        "teams": ev.teams, "attendees": ev.attendees, "location": ev.location, "room": ev.room.as_ref().map(room_json), "body": ev.body,
        "repeat": ev.recurrence.as_ref().map(|r| r.describe()),
        "web_link": r["webLink"], "teams_url": r["onlineMeeting"]["joinUrl"], "id": r["id"],
    })
}

/// Load the meeting, apply the args and (unless dry_run) PATCH it; Graph emails the update at once.
/// Returns the event as sent, the meeting as it was, the list of changes, and Graph's reply.
fn update_from_args(a: &UpdateArgs) -> Result<(NewEvent, graph::Meeting, Vec<String>, serde_json::Value), String> {
    let mut m = graph::meeting(&a.id)?;
    let me = graph::my_email()?;
    // rooms are checked on the date asked about: the occurrence's own (a series master's start is its first-ever day)
    let (occ_day, own) = (m.start.date(), m.own(&me));
    if a.series && !m.series {
        let master = m.master.clone().ok_or("that meeting is not part of a series")?;
        m = graph::meeting(&master)?;
    }
    if !m.mine { return Err(format!("Only the organizer can change this meeting (organized by {}).", m.organizer)); }
    let start = match a.start_time.as_deref().map(parse_datetime).transpose()? {
        // a series keeps its days: only the time of day moves (the master's start is the first occurrence)
        Some(t) if m.series => m.start.date().and_time(t.time()),
        Some(t) => t,
        None => m.start,
    };
    let length = match &a.duration { Some(d) => parse_duration(d)?, None => (m.end - m.start).num_minutes() as u32 };
    let end = add_minutes(start, length);
    let check_day = if m.series { occ_day } else { start.date() };
    let (check_start, check_end) = (check_day.and_time(start.time()), check_day.and_time(start.time()) + (end - start));
    let attendees = match &a.attendees { Some(l) => resolve_all(l)?, None => m.attendees.iter().map(|c| c.email.clone()).collect() };
    let mut ev = NewEvent {
        title: a.title.clone().unwrap_or_else(|| m.subject.clone()), start, end, attendees, location: None, room: None,
        body: a.body.clone(), recurrence: None, teams: a.teams && !m.teams, teams_off: false, keep_people: false,
    };
    let moved = (start, end) != (m.start, m.end);
    let mut changes = vec![];
    if ev.title != m.subject { changes.push(format!("subject: {} -> {}", m.subject, ev.title)); }
    if moved && m.series {
        changes.push(format!("time of every occurrence: {}-{} -> {}-{}", m.start.format("%H:%M"), m.end.format("%H:%M"), start.format("%H:%M"), end.format("%H:%M")));
    } else if moved {
        changes.push(format!("time: {} -> {}", span(m.start, m.end), span(start, end)));
    }
    if a.attendees.is_some() {
        let was: Vec<String> = m.attendees.iter().map(|c| c.email.to_lowercase()).collect();
        let now: Vec<String> = ev.attendees.iter().map(|e| e.to_lowercase()).collect();
        let added: Vec<_> = now.iter().filter(|e| !was.contains(e)).cloned().collect();
        let removed: Vec<_> = was.iter().filter(|e| !now.contains(e)).cloned().collect();
        if !added.is_empty() { changes.push(format!("added: {}", added.join(", "))); }
        if !removed.is_empty() { changes.push(format!("removed: {}", removed.join(", "))); }
    }
    if ev.body.is_some() { changes.push("description replaced".into()); }
    if ev.teams { changes.push("Teams link added".into()); }
    let room_name = |r: &Option<(String, String)>| r.as_ref().map_or("none".to_string(), |r| r.1.clone());
    if a.room || a.room_id.is_some() {
        let r = book_room(ev.attendees.len() as u32 + 1, a.room_id.as_deref(), check_start, check_end, Some(&own))?;
        if m.room.as_ref().is_none_or(|(e, _)| !e.eq_ignore_ascii_case(&r.email)) { changes.push(format!("room: {} -> {}", room_name(&m.room), r.name)); }
        ev.room = Some(r);
    } else if a.no_room {
        if m.room.is_some() {
            changes.push(format!("room removed: {}", room_name(&m.room)));
            ev.location = Some(String::new());
        }
    } else if let Some((email, name)) = &m.room {
        // the booked room moves with the meeting, so it has to be free at the new time
        if moved && !graph::free_for(std::slice::from_ref(email), check_start, check_end, Some(&own))?[0] {
            return Err(format!("{name} is busy at the new time: pass room to book another free room, or no_room to drop it."));
        }
        ev.room = Some(graph::Room { id: String::new(), name: name.clone(), email: email.clone(), seats: 0, building: None, floor: None });
    }
    if changes.is_empty() { return Err("Nothing to change: the meeting already looks like that.".into()); }
    // untouched people and room: leave the attendee list alone (keeps optional attendees as they are)
    ev.keep_people = a.attendees.is_none() && !a.room && a.room_id.is_none() && !(a.no_room && m.room.is_some());
    let r = if a.dry_run { serde_json::Value::Null } else { graph::update_event(&m.id, &ev)? };
    Ok((ev, m, changes, r))
}

fn span(a: chrono::NaiveDateTime, b: chrono::NaiveDateTime) -> String {
    format!("{} {}-{}", a.format("%a %Y-%m-%d"), a.format("%H:%M"), b.format("%H:%M"))
}

fn update_json(ev: &NewEvent, m: &graph::Meeting, changes: &[String], r: &serde_json::Value, dry_run: bool) -> serde_json::Value {
    serde_json::json!({
        "updated": !dry_run, "id": m.id, "series": m.series, "title": ev.title, "changes": changes,
        "was": {"start": iso(m.start), "end": iso(m.end)}, "start": iso(ev.start), "end": iso(ev.end), "timezone": tz_name(),
        "attendees": ev.attendees, "room": ev.room.as_ref().map(|r| serde_json::json!({"name": r.name, "email": r.email})),
        "web_link": r["webLink"],
    })
}

fn update(a: UpdateArgs) -> Result<(), String> {
    let (ev, m, changes, r) = update_from_args(&a)?;
    if a.json {
        println!("{}", update_json(&ev, &m, &changes, &r, a.dry_run));
        return Ok(());
    }
    println!("{} {}: {}", if a.dry_run { "Would update" } else { "Updated" }, if m.series { "series" } else { "meeting" }, ev.title);
    changes.iter().for_each(|c| println!("  {c}"));
    if !a.dry_run && !ev.attendees.is_empty() { println!("  (update emailed to {})", ev.attendees.join(", ")); }
    Ok(())
}

fn schedule(a: ScheduleArgs) -> Result<(), String> {
    let (ev, r) = create_from_args(&a)?;
    let repeat = ev.recurrence.as_ref().map(|r| r.describe());
    if a.json {
        println!("{}", schedule_json(&ev, &r, a.dry_run));
        return Ok(());
    }
    println!("{} event: {}", if a.dry_run { "Would create" } else { "Created" }, ev.title);
    if !ev.attendees.is_empty() {
        // Graph mails the invitation the moment the event is created - there is no
        // draft state to review first, unlike the OWA compose deeplink.
        println!("  Invited: {}{}", ev.attendees.join(", "), if a.dry_run { "" } else { " (invitations sent)" });
    }
    println!("  Start:   {} ({})", ev.start.format("%Y-%m-%d %H:%M"), tz_name());
    println!("  End:     {} ({})", ev.end.format("%Y-%m-%d %H:%M"), tz_name());
    if let Some(r) = repeat { println!("  Repeat:  {r}"); }
    if let Some(room) = &ev.room { println!("  Room:    {} ({} seats{})", room.name, room.seats, room.floor.map(|f| format!(", floor {f}")).unwrap_or_default()); }
    if ev.teams {
        println!("  Teams:   {}", r["onlineMeeting"]["joinUrl"].as_str().unwrap_or(if a.dry_run { "(will be attached)" } else { "(none returned)" }));
    }
    if !a.dry_run {
        println!("  Web URL: {}", r["webLink"].as_str().unwrap_or_default());
        println!("  Id:      {}", r["id"].as_str().unwrap_or_default());
    }
    Ok(())
}

fn compose(title: &str, start: &str, duration: &str, attendees: Option<String>, location: Option<String>, body: Option<String>, no_open: bool) -> Result<(), String> {
    let start = parse_datetime(start)?;
    let end = add_minutes(start, parse_duration(duration)?);
    let to = resolve_all(&attendees.unwrap_or_default())?;
    // startdt/enddt are naive wall-clock, interpreted in the mailbox zone - no Z suffix.
    let mut q = vec![("subject", title.to_string()), ("startdt", iso(start)), ("enddt", iso(end))];
    if !to.is_empty() {
        q.push(("to", to.join(",")));
    }
    q.extend(location.map(|l| ("location", l)));
    q.extend(body.map(|b| ("body", b)));
    let q = q.iter().map(|(k, v)| format!("{k}={}", graph::enc(v))).collect::<Vec<_>>().join("&");
    let url = format!("https://outlook.office.com/calendar/deeplink/compose?{q}");
    println!("Subject:   {title}");
    println!("When:      {}-{} ({})", start.format("%Y-%m-%d %H:%M"), end.format("%H:%M"), tz_name());
    println!("Attendees: {}", if to.is_empty() { "(none)".into() } else { to.join(", ") });
    println!("URL:       {url}");
    if !no_open {
        std::process::Command::new("open").arg(&url).status().map_err(|e| e.to_string())?;
        println!("Opened in the default browser - click Send to invite.");
    }
    Ok(())
}

pub struct FreeSlots {
    length: u32,
    days: Vec<NaiveDate>,
    me: String,
    sched: Vec<String>,
    all: Vec<Slot>,
}

impl FreeSlots {
    fn label(&self, e: &str) -> String {
        if e.eq_ignore_ascii_case(&self.me) { "you".to_string() } else { e.split('@').next().unwrap_or(e).to_string() }
    }

    /// JSON with ISO start/end times usable by `schedule`.
    pub fn to_json(&self, top: usize) -> serde_json::Value {
        let at = |s: &Slot, m: u32| format!("{}T{}:00", s.day, hhmm(m));
        let slot = |s: &Slot| serde_json::json!({"day": s.day.to_string(), "start": at(s, s.start), "end": at(s, s.end), "tier": s.tier, "holds": s.holds, "note": describe(s)});
        let ranked = rank_slots(self.all.clone());
        serde_json::json!({
            "timezone": tz_name(), "duration_minutes": self.length, "attendees": self.sched,
            "top": ranked.iter().take(top).map(slot).collect::<Vec<_>>(),
            "all": ranked.iter().map(slot).collect::<Vec<_>>(),
        })
    }
}

/// Mutually-free slots for you plus `attendees` (emails or names) over `days` workdays.
pub fn find_free_slots(attendees: &str, duration: &str, from: Option<String>, days: usize, window: &str) -> Result<FreeSlots, String> {
    let length = parse_duration(duration)?;
    if length % SLOT != 0 {
        return Err(format!("Duration must be a multiple of {SLOT} minutes."));
    }
    let (a, b) = window.split_once('-').ok_or("Invalid --window, expected HH:MM-HH:MM")?;
    let win = (parse_hhmm(a)?, parse_hhmm(b)?);
    let (today, now_min) = local_now();
    let from = match from {
        Some(f) => NaiveDate::parse_from_str(&f, "%Y-%m-%d").map_err(|_| format!("Invalid --from: '{f}'"))?,
        None => today,
    };
    let days = workdays(from, days);

    let others = resolve_all(attendees)?;
    let me = graph::my_email()?;
    let mut sched = vec![me.clone()];
    sched.extend(others.into_iter().filter(|o| !o.eq_ignore_ascii_case(&me)));
    let mut out = FreeSlots { length, days, me, sched, all: vec![] };

    // One getSchedule call for the whole span (getSchedule knows nothing about working
    // hours, so each day is sliced to its window; parallel per-day calls get throttled).
    let slot_count = ((win.1 - win.0) / SLOT) as usize;
    for (day, views) in graph::range_views(&out.sched, &out.days, win, None)? {
        let views: Vec<_> = views.into_iter().map(|(id, v, _)| (out.label(&id), v)).collect();
        let not_before = if day == today { now_min } else { 0 };
        out.all.extend(find_slots(day, win.0, slot_count, &views, "you", (length / SLOT) as usize, not_before));
    }
    Ok(out)
}

fn free_slots(attendees: &str, duration: &str, from: Option<String>, days: usize, window: &str, top: usize, json: bool) -> Result<(), String> {
    let fs = find_free_slots(attendees, duration, from, days, window)?;
    if json {
        println!("{}", fs.to_json(top));
        return Ok(());
    }
    let (length, days, sched, all) = (fs.length, &fs.days, &fs.sched, &fs.all);
    let label = |e: &str| fs.label(e);
    println!("{length}-min slots, {window} {}, {} - {}", tz_name(), day_label(days[0]), day_label(days[days.len() - 1]));
    println!("Attendees: {}", sched.iter().map(|s| format!("{} <{s}>", label(s))).collect::<Vec<_>>().join(", "));
    let ranked = rank_slots(all.clone());
    println!("\nTOP PICKS");
    if ranked.is_empty() {
        println!("  none - widen --days or --window, or ask attendees directly");
        return Ok(());
    }
    for (i, s) in ranked.iter().take(top).enumerate() {
        println!("  {}. {} {}-{}  {}", i + 1, day_label(s.day), hhmm(s.start), hhmm(s.end), describe(s));
    }
    for (title, tier) in [("EVERYONE FREE", 0), ("ONE OR MORE TENTATIVE", 1)] {
        println!("\n{title}");
        let mut any = false;
        for day in days {
            let ds: Vec<Slot> = all.iter().filter(|s| s.day == *day && s.tier == tier).cloned().collect();
            for (ws, we) in merge_windows(&ds) {
                let mut holds: Vec<&str> = vec![];
                for s in ds.iter().filter(|s| s.start < we && s.end > ws) {
                    for h in &s.holds { if !holds.contains(&h.as_str()) { holds.push(h); } }
                }
                let h = if holds.is_empty() { String::new() } else { format!("  holds: {}", holds.join(", ")) };
                println!("  {}  {}-{}{h}", day_label(*day), hhmm(ws), hhmm(we));
                any = true;
            }
        }
        if !any {
            println!("  none");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// clap's own consistency check: flag names, conflicts and requirements refer to real arguments.
    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }
}
