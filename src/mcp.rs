// MCP server over stdio: `meetings-manager mcp`. stdout is the protocol, so everything else goes to stderr.
// Tools wrap the same logic as the CLI and never start an interactive login (see auth::NON_INTERACTIVE).
use crate::graph;
use crate::slots::*;
use crate::{ScheduleArgs, UpdateArgs, availability_entry, create_from_args, find_free_slots, rooms_json, schedule_json, update_from_args, update_json};
use rmcp::{ServerHandler, ServiceExt, handler::server::{router::tool::ToolRouter, wrapper::Parameters}, model::{ServerCapabilities, ServerConfig}, tool, tool_handler, tool_router, transport::stdio};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, JsonSchema)]
struct ResolveArgs {
    /// Display name (fuzzy)
    name: String,
}

#[derive(Deserialize, JsonSchema)]
struct AvailabilityArgs {
    /// Start time, YYYY-MM-DD HH:MM (local)
    start_time: String,
    /// End time, YYYY-MM-DD HH:MM (local)
    end_time: String,
    /// Contact email address, or a display name to resolve
    name_or_email: String,
}

#[derive(Deserialize, JsonSchema)]
struct FreeSlotsArgs {
    /// Comma-separated emails or names. You are always included.
    attendees: String,
    /// Meeting length, minutes or HH:MM (default 30; multiple of 30 minutes)
    duration: Option<String>,
    /// First day to scan, YYYY-MM-DD (default: today)
    from: Option<String>,
    /// Number of workdays (Sun-Thu) to scan (default 5)
    days: Option<usize>,
    /// Working hours, local, HH:MM-HH:MM (default 09:00-19:00)
    window: Option<String>,
    /// How many ranked picks to put in "top" (default 3)
    top: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
struct ScheduleMeetingArgs {
    /// Meeting subject
    title: String,
    /// Start time, YYYY-MM-DD HH:MM (local)
    start_time: String,
    /// Duration, minutes or HH:MM
    duration: String,
    /// Comma-separated emails or names
    attendees: Option<String>,
    /// Location / meeting room
    location: Option<String>,
    /// Invitation body
    body: Option<String>,
    /// Recurrence: daily | weekly | biweekly | monthly
    repeat: Option<String>,
    /// End the series after N occurrences (needs repeat)
    count: Option<u32>,
    /// End the series on this date, YYYY-MM-DD (needs repeat)
    until: Option<String>,
    /// Do not attach a Teams meeting link (one is added by default)
    no_teams: Option<bool>,
    /// Book a free meeting room in the user's saved building: preferred floor first, then the smallest that fits (default false). A series is checked on its first occurrence only
    room: Option<bool>,
    /// Book this specific room (an id from find_rooms); fails if it is busy
    room_id: Option<String>,
    /// Resolve everything and report what would be created, without creating or inviting (default false)
    dry_run: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct FindRoomsArgs {
    /// Start time, YYYY-MM-DD HH:MM (local)
    start_time: String,
    /// Duration, minutes or HH:MM (default 30)
    duration: Option<String>,
    /// People the room must seat, the user included (default 2)
    seats: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
struct UpdateMeetingArgs {
    /// Meeting id from list_meetings. An occurrence id changes that one date only
    id: String,
    /// Change the whole series the occurrence belongs to; only the time of day of start_time is used (default false)
    series: Option<bool>,
    /// New subject
    title: Option<String>,
    /// New start time, YYYY-MM-DD HH:MM (local); the length stays unless duration is given
    start_time: Option<String>,
    /// New duration, minutes or HH:MM
    duration: Option<String>,
    /// Replace the attendee list: comma-separated emails or names (pass the full new list)
    attendees: Option<String>,
    /// Replace the description (plain text; the Teams join text in the old one is dropped, the Teams link stays)
    body: Option<String>,
    /// Add a Teams link (default false; removing one is not supported)
    teams: Option<bool>,
    /// Book a free room in the saved building, replacing the current one (default false)
    room: Option<bool>,
    /// Book this specific room (an id from find_rooms), replacing the current one
    room_id: Option<String>,
    /// Remove the room (default false)
    no_room: Option<bool>,
    /// Report what would change, without updating or emailing anyone (default false)
    dry_run: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct ListMeetingsArgs {
    /// First day, YYYY-MM-DD
    from: String,
    /// Last day, YYYY-MM-DD (inclusive)
    to: String,
}

/// Run blocking (ureq) work off the async runtime; errors become tool errors.
async fn blocking(f: impl FnOnce() -> Result<Value, String> + Send + 'static) -> Result<String, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?.map(|v| v.to_string())
}

#[derive(Clone)]
struct Server {
    tool_router: ToolRouter<Server>,
}

#[tool_router]
impl Server {
    #[tool(description = "List Outlook/M365 contacts matching a name, best match first, as [{name,email,title}]. Use it to disambiguate before scheduling.")]
    async fn resolve_person(&self, Parameters(a): Parameters<ResolveArgs>) -> Result<String, String> {
        blocking(move || {
            let found = graph::search_people(&a.name)?;
            Ok(Value::Array(found.iter().map(|c| json!({"name": c.name, "email": c.email, "title": c.title})).collect()))
        })
        .await
    }

    #[tool(description = "Check one contact's availability in a time window. Returns the Graph schedule entry: availabilityView (30-min slots, 0=free 1=tentative 2=busy 3=oof 4=working-elsewhere) and scheduleItems.")]
    async fn availability(&self, Parameters(a): Parameters<AvailabilityArgs>) -> Result<String, String> {
        blocking(move || {
            let (email, start, end, entry) = availability_entry(&a.start_time, &a.end_time, &a.name_or_email)?;
            Ok(json!({"email": email, "start": start, "end": end, "timezone": tz_name(), "schedule": entry}))
        })
        .await
    }

    #[tool(description = "Find and rank mutually-free meeting slots across upcoming workdays (Sun-Thu) for you plus the attendees. Returns {top, all} with ISO start/end usable by schedule_meeting.")]
    async fn free_slots(&self, Parameters(a): Parameters<FreeSlotsArgs>) -> Result<String, String> {
        blocking(move || {
            let fs = find_free_slots(&a.attendees, a.duration.as_deref().unwrap_or("30"), a.from, a.days.unwrap_or(5), a.window.as_deref().unwrap_or("09:00-19:00"))?;
            Ok(fs.to_json(a.top.unwrap_or(3)))
        })
        .await
    }

    #[tool(description = "Create a calendar event on the user's own calendar. WARNING: when attendees are given, Microsoft Graph emails real invitations immediately (no draft); confirm with the user first, or pass dry_run=true to preview. Teams link is attached unless no_teams.")]
    async fn schedule_meeting(&self, Parameters(a): Parameters<ScheduleMeetingArgs>) -> Result<String, String> {
        blocking(move || {
            let dry_run = a.dry_run.unwrap_or(false);
            let args = ScheduleArgs {
                title: a.title, start_time: a.start_time, duration: a.duration, attendees: a.attendees, location: a.location, body: a.body, body_file: None,
                repeat: a.repeat, count: a.count, until: a.until, no_teams: a.no_teams.unwrap_or(false), room: a.room.unwrap_or(false), room_id: a.room_id, dry_run, json: true,
            };
            if args.room && args.room_id.is_some() { return Err("pass room or room_id, not both".into()); }
            let (ev, r) = create_from_args(&args)?;
            Ok(schedule_json(&ev, &r, dry_run))
        })
        .await
    }

    #[tool(description = "List the meeting rooms in the user's saved building (set in the TUI room setup) that seat `seats`, best first (preferred floor, then smallest), each with free=true/false for the slot. Use an id as room_id in schedule_meeting or update_meeting.")]
    async fn find_rooms(&self, Parameters(a): Parameters<FindRoomsArgs>) -> Result<String, String> {
        blocking(move || rooms_json(&a.start_time, a.duration.as_deref().unwrap_or("30"), a.seats.unwrap_or(2))).await
    }

    #[tool(description = "Change a meeting the user organizes: time, length, subject, attendees, description, Teams, room. WARNING: Microsoft Graph emails the update to every attendee immediately; confirm with the user first, or pass dry_run=true to preview. Returns the list of changes. A booked room moves with the meeting and must be free at the new time. Cancelling is not supported.")]
    async fn update_meeting(&self, Parameters(a): Parameters<UpdateMeetingArgs>) -> Result<String, String> {
        blocking(move || {
            let dry_run = a.dry_run.unwrap_or(false);
            let args = UpdateArgs {
                id: a.id, series: a.series.unwrap_or(false), title: a.title, start_time: a.start_time, duration: a.duration, attendees: a.attendees, body: a.body,
                teams: a.teams.unwrap_or(false), room: a.room.unwrap_or(false), room_id: a.room_id, no_room: a.no_room.unwrap_or(false), dry_run, json: true,
            };
            if args.room && args.room_id.is_some() { return Err("pass room or room_id, not both".into()); }
            if args.no_room && (args.room || args.room_id.is_some()) { return Err("no_room cannot be combined with room or room_id".into()); }
            let (ev, m, changes, r) = update_from_args(&args)?;
            Ok(update_json(&ev, &m, &changes, &r, dry_run))
        })
        .await
    }

    #[tool(description = "List the user's calendar meetings between two local days (inclusive), organizer or not, sorted by start.")]
    async fn list_meetings(&self, Parameters(a): Parameters<ListMeetingsArgs>) -> Result<String, String> {
        blocking(move || {
            let day = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| format!("Invalid date: '{s}'"));
            let (from, to) = (day(&a.from)?, day(&a.to)?);
            let mut ms: Vec<_> = graph::my_meetings(from, to)?.into_iter().filter(|m| m.start.date() >= from && m.start.date() <= to).collect();
            ms.sort_by_key(|m| m.start);
            Ok(Value::Array(ms.iter().map(|m| json!({
                "id": m.id, "subject": m.subject, "start": iso(m.start), "end": iso(m.end), "timezone": tz_name(),
                "attendees": m.attendees.iter().map(|c| json!({"name": c.name, "email": c.email})).collect::<Vec<_>>(),
                "room": m.room.as_ref().map(|r| &r.1), "teams": m.teams, "mine": m.mine, "recurring": m.series || m.master.is_some(),
            })).collect()))
        })
        .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Outlook calendar tools. If a tool reports it is not signed in, tell the user to run `meetings-manager login` in a terminal. If a name is ambiguous the error lists candidates: ask the user which one, then retry with the email.")
    }
}

pub fn run() -> Result<(), String> {
    crate::auth::NON_INTERACTIVE.store(true, std::sync::atomic::Ordering::Relaxed);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let svc = Server { tool_router: Server::tool_router() }.serve(stdio()).await.map_err(|e| e.to_string())?;
        svc.waiting().await.map(|_| ()).map_err(|e| e.to_string())
    })
}
