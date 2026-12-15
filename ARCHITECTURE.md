# Architecture

Purpose: the map of the code for planning a change: the shape of the program, its three front ends, where each concern lives, the Microsoft Graph calls and scopes, local storage, and where the tests are. Behaviour as a user sees it is in [README.md](README.md); how a change is made is in [CONTRIBUTING.md](CONTRIBUTING.md).

## The shape in one paragraph

One Rust binary, `meetings-manager`, that talks to Outlook / Microsoft 365 as the signed-in user through Microsoft Graph over HTTPS (blocking `ureq` calls, no SDK). It has three front ends over the same Graph layer: a full-screen TUI (no arguments), one-shot CLI commands, and an MCP server over stdio (`meetings-manager mcp`) for agents. There is no server of its own and no database: the state is the user's calendar in Exchange, plus a refresh token in the OS keychain and a small config file. Times are naive local wall-clock times; Graph gets `dateTime` + `timeZone` and does the conversion.

## Front ends

| Front end | Entry | What it does | Notes |
|---|---|---|---|
| TUI | `main.rs` → `tui::run()` | The scheduling assistant: people, 5-day free/busy grid, rooms, edit an existing meeting (`e` / `E`), send | Graph calls run on background threads (`thread::spawn`) and come back as `Msg` values on a channel; the event loop never blocks on the network. ratatui + crossterm |
| CLI | `main.rs` (`enum Cmd`, `run`) | `availability`, `schedule`, `update`, `rooms`, `resolve`, `free-slots`, `compose`, `login` | clap derive. `ScheduleArgs` and `UpdateArgs` are shared with the MCP server. Exit 1 on error, 2 on an ambiguous name (`graph::AMBIGUOUS`) and on usage errors |
| MCP server | `main.rs` `Cmd::Mcp` → `mcp::run()` | Tools `resolve_person`, `availability`, `free_slots`, `schedule_meeting`, `list_meetings`, `find_rooms`, `update_meeting` | rmcp over stdio, tokio runtime; each tool runs the blocking CLI logic in `spawn_blocking`. stdout is the protocol, so nothing else may print there. Never starts a login (`auth::NON_INTERACTIVE`) |

An MCP tool is a thin wrapper: it builds the CLI's args struct (or calls the same helper) and returns JSON. Logic shared by the CLI and MCP lives in `main.rs` (`create_from_args`, `update_from_args`, `rooms_json`, `find_free_slots`, `availability_entry`); the TUI calls `graph` directly with its own state.

## Code map (`src/`)

| File | Concern |
|---|---|
| `main.rs` | CLI definition (`Cli`, `Cmd`, `ScheduleArgs`, `UpdateArgs`), dispatch, the shared CLI/MCP logic: create, update (diff into a `changes` list, room handling), room listing and booking (`book_room`, `saved_building`), free-slot search (`FreeSlots`, `find_free_slots`), JSON and text output, `compose` (Outlook Web deeplink) |
| `mcp.rs` | MCP server: one `#[tool]` method and one args struct per tool. Field `///` comments become the parameter descriptions agents see |
| `graph.rs` | Every Graph request (`graph`, `graph_h`), people resolution (`search_people`, `resolve_email`, `resolve_all`), events (`NewEvent`, `event_json`, `create_event`, `update_event`), reading meetings (`Meeting`, `my_meetings`, `meeting`, `parse_meeting`), recurrence (`Recurrence`, `Repeat`, `Until`), rooms (`Room`, `all_rooms`, `fitting`, `by_preference`, `check_room`, `pick_room`, `free_for`), free/busy (`get_schedule`, `view_of`, `range_views`, `room_views`) |
| `slots.rs` | Time helpers (`parse_datetime`, `parse_duration`, `iso`, `tz_name`, `workdays` Sun-Thu) and the slot search and ranking shared by `free-slots` and the TUI (`find_slots`, `rank_slots`, tiers) |
| `auth.rs` | Entra sign-in without MSAL: refresh-token grant, device-code fallback, per-scope access-token cache, refresh token in the OS keychain (`/usr/bin/security` on macOS, the keyring crate elsewhere), migration from the legacy token files |
| `config.rs` | `~/.config/meetings-manager/config.json`: room building, preferred floor, excluded rooms (written by the TUI room setup, read by everything that books a room) |
| `tui.rs` | The TUI: `App` state, modes (`Mode`), key handling, layout and drawing of the grid (lanes for overlapping meetings), room modal, edit mode, sending |
| `rooms.json` | Building and floor overrides keyed by Graph room id, compiled in (`include_str!`), for rooms the tenant leaves unset |

## Data flow of the main operations

- **Resolve a person:** `/me/people?$search` (ranked by interaction) merged with a directory search (`/users?$search` on display name or mail); an exact display-name match wins. Several matches → `AMBIGUOUS` error listing them. An address is passed through as is.
- **Free/busy and slots:** `POST /me/calendar/getSchedule` for you plus the attendees, 30-minute `availabilityView` per person (`slots::SLOT`). `find_slots` turns the views into candidate slots per workday (Sun-Thu) and `rank_slots` orders them: tier 0 (everyone free or working elsewhere) before tier 1 (someone tentative or unknown; busy and out of office are dropped), then "between meetings", "next to a meeting", "open block", then earliest.
- **Create:** `NewEvent` → `event_json(patch = false)` → `POST /me/events`. Graph emails the invitations the moment the event exists; there is no draft. A room is a `resource` attendee plus the location's mailbox.
- **Update:** `meeting(id)` reads the event (an occurrence id, or the series master with `--series`), the args are applied, and `event_json(patch = true)` → `PATCH /me/events/{id}`; Graph emails the update. `keep_people` leaves the attendee list out of the PATCH when people and room are unchanged, so optional attendees stay optional. A booked room moves with the meeting and is checked free at the new time, on the occurrence's own date for a series.
- **Rooms:** `GET /places/microsoft.graph.room` (with `rooms.json` overrides) → `fitting` (building, seats, exclusions) → `by_preference` (preferred floor, then smallest) → `free_for` (getSchedule on the room mailboxes over the whole 30-minute slots the meeting touches, not counting the edited meeting's own booking via `Own`).
- **List meetings:** `GET /me/calendarView` for the window widened by a day each side (UTC), paged, filtered to the local days.

## Graph scopes

Scopes are requested per call, not all at once (`auth.rs`): each extra scope can need tenant admin consent, and free/busy needs only `Calendars.ReadBasic`.

| Constant | Scopes | Used for |
|---|---|---|
| `FREE_BUSY` | `Calendars.ReadBasic` | getSchedule |
| `WRITE_EVENTS` | `Calendars.ReadWrite` | create, update, read and list events |
| `PEOPLE` | `People.Read` | `/me/people` search |
| `DIRECTORY` | `User.ReadBasic.All` | directory search |
| `PLACES` | `Place.Read.All` | the room list |

Graph limits: a getSchedule window must be at least one 30-minute interval; several clients hitting the same mailbox at once get `429 ApplicationThrottled` (MailboxConcurrency), and the code has no retry for it yet.

## Storage

| What | Where |
|---|---|
| Refresh token | macOS keychain (via `/usr/bin/security`), Windows Credential Manager, Linux Secret Service |
| Room setup | `~/.config/meetings-manager/config.json` (`building`, `floor`, `excluded_rooms`) |
| Built binary | `bin/meetings-manager` (git-ignored; `./build.sh` copies `target/release/meetings-manager` there by rename, so a running copy keeps its inode) |
| QA reports | `target/qa/<UTC time>.md` (`./qa.sh`) |

## Distribution

Colleagues install with Homebrew (`vitalybe/tap/meetings-manager`), which builds a tagged tarball; `./release.sh X.Y.Z` cuts a release (see [CONTRIBUTING.md](CONTRIBUTING.md) "Releasing"). The Claude Code plugin in `plugins/meetings-manager/` (marketplace in `.claude-plugin/`) registers the MCP server and a skill that tells an agent how to use the tools; it needs the binary on `PATH`.

## Tests

| Where | What | Needs |
|---|---|---|
| `#[cfg(test)]` modules in `src/` | Pure logic: slot search and ranking, `event_json` payloads, recurrence JSON, meeting parsing, room ordering and slot windows, TUI layout and keys, the CLI definition | nothing |
| `tests/cli.rs` | The binary as a user runs it: help, version, usage errors, input errors that fail before any Graph call | nothing |
| `tests/mcp.rs` | The MCP contract over stdio: the tool set, parameter descriptions, required parameters, the WARNING and `dry_run` on sending tools, argument errors as tool errors | nothing (tools/list needs no login) |
| `tests/docs.rs` | README names every command and tool, this file names every module, links resolve, house style | nothing |
| `tests/live.rs` | Read-only Graph calls and dry runs on the real account (`#[ignore]`, run by `./qa.sh live`) | `meetings-manager login` |
| `tests/tui.rs` | The real TUI in a terminal: frame, fields, toggles, cursor, too-small notice, quit (`#[ignore]`, run by `./qa.sh tui`) | herdr, `meetings-manager login` |
| `tests/common/mod.rs` | Helpers: run the binary, an MCP client, `call_safe` (refuses a sending tool without `dry_run`) | - |
| `tests/common/herdr.rs` | A private headless herdr session per test, a pane running the built binary, keys and text in (refusing `S`), screen text out, foreground process | herdr |
| `tests/clippy-baseline.txt` | The clippy warnings that already exist, so `./qa.sh clippy` fails only on new ones | - |

There are no Graph fakes: logic that needs Graph is covered by the live and TUI levels, and logic that does not is kept in pure functions (`event_json`, `find_slots`, `slot_window`) so unit tests can reach it.
