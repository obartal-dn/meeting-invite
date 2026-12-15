# meetings-manager

Schedule Outlook / Microsoft 365 meetings from the terminal. Pick people, see everyone's free/busy, and send the invite, either in a TUI or with one-shot commands.

## Install

With Homebrew (macOS):

```sh
brew install vitalybe/tap/meetings-manager
meetings-manager login                         # one-time sign-in (device code)
```

From source (requires [Rust](https://rustup.rs)):

```sh
./build.sh                                   # builds bin/meetings-manager
ln -s "$PWD/bin/meetings-manager" ~/bin/meetings-manager   # or anywhere on your PATH
meetings-manager login                         # one-time sign-in (device code)
```

The login is stored in the OS keychain (macOS Keychain, Windows Credential Manager, or Secret Service on Linux).

## TUI

Run `meetings-manager` with no arguments.

| Key | Action |
|-----|--------|
| `t` | add people (type a name or email, Enter to add) |
| `x` | remove the last person |
| `s` | edit the subject (Tab completes a suggestion) |
| `d` | edit the description |
| `r` | set recurrence |
| `v` | toggle the Teams link |
| `p` | room booking on/off (off by default). The first time it opens a setup modal; after that it toggles with your remembered choice. The room is picked when you send |
| `R` | choose a specific room for the selected slot (free rooms first, busy ones last). "Automatic (best fit)" goes back to the default. A chosen room stays chosen as you move the slot and shows a warning when it is busy |
| `P` | room setup modal. Location tab: up/down selects, left/right switches between building and preferred floor (tried first, others still used). Rooms tab: up/down selects, Space excludes or includes a room. Tab switches tabs, Enter confirms, Esc cancels |
| arrows | move the time slot. Where several of your meetings overlap the slot, Left/Right first move between them (the lanes), and only past the outermost lane go on to the next or previous day; arriving in a day from the left selects its leftmost meeting, from the right its rightmost. Up/Down keep the selected meeting while it still overlaps the new slot |
| `+` / `-` | longer / shorter meeting |
| `m` | only mine: other people's meetings show as dim "busy" blocks (they stay busy, so slots never look free). The grid title shows `ONLY MINE (m)`. Not remembered between sessions |
| `e` | edit the meeting under the grid cursor (the selected one when several overlap; only meetings you organize; the shortcut bar shows `e` only then). On a recurring meeting this edits that one occurrence |
| `E` | edit the whole series of the meeting under the cursor (shown only over a recurring meeting you organize) |
| `n` | in edit mode, leave it and start a blank new meeting |
| `S` | send the invite (in edit mode: update the meeting) |
| `q` | quit |

### Layout

The grid shows 20 half-hour slots (09:00-18:30) for five days. Every slot has the same height, 1 to 4 rows, as many as the terminal allows: a meeting spanning k slots gets k times that many rows. A meeting is a filled block: red when busy (tentative or unknown counts as busy), cyan when you organize it (with `m`, other people's meetings turn dim grey and read "busy"). Its title wraps within the day column (ending in an ellipsis when it is too long) and spare rows show the organizer, then the people count; the time is read in the gutter, the Meeting panel and the line under the grid. Text sits one cell in from the block edge. The number of text rows depends only on the block's height: with 2 or more rows per slot every block reserves its last row as a thin strip, so a block with `t` total rows has `t - 1` text rows (30 min / 60 min: 1/3 rows at 2 per slot, 2/5 at 3, 3/7 at 4); at 1 row per slot nothing is reserved, and touching blocks of the same tint alternate between two shades. The cursor is a bright blue bold fill, distinct from every block tint, and covers whole slots; the reserved row inside it is a blue half-height strip, so the selection is as tall as the block. Meetings on your own calendar that overlap sit side by side in lanes (up to 3, each at least 5 cells wide, with a 1-cell gap; a 17-cell column splits 8|1|8 or 5|1|5|1|5). Each lane is a block from the meeting's own start row to its end row, with the same text and reserved-row rules; the title wraps in the lane width and the organizer and people count appear only while rows remain. Where meetings do not overlap the column is a single full-width lane. Meetings beyond the lanes fold into a `+N` marker in the last lane's first row of the overlapped region. Other people's availability that is not on your calendar stays one block per slot run. The cursor colours only the selected meeting's lane. Free slots read " free" (same one-cell indent) with no fill. When the terminal is too short for one row per slot, the grid scrolls with the cursor always in view and the bottom border names the hidden hours (`^ 09:00-09:30 above | v 17:30-19:00 below`). A dim colour legend sits above the shortcut bar: busy, mine, selected, free, and `others (dim)` while `m` is on.

The line under the grid describes the cursor: the full meeting title and its organizer (with `(you)` and `press e to edit` for your own meetings), `busy (no details)` for busy slots whose subject is hidden, or `everyone free`. When several meetings overlap the cursor slot it is prefixed `[i/k]` (left to right) and ends with `arrows: switch`.

The shortcut bar below groups keys by topic (COMPOSE, ROOM, MEETING, NAVIGATE, SEND) in fixed columns. On narrower terminals whole topics move to an extra band of three lines. The MEETING column stays empty unless the cursor is on a meeting you organize.

Size limits: at least 100 columns by 14 rows; below that only a "Terminal too small" notice is drawn and only `q` and Ctrl-C act. Wider terminals use the full width (day columns grow); extra rows stay blank below the grid.

### Editing a meeting

The Meeting panel says which mode you are in. Composing a new meeting it is titled "Meeting - new" and the bottom bar shows `NORMAL`. Move the grid cursor onto one of your meetings (the line under the grid then says `Organizer: <you> (you)  press e to edit`) and press `e`: the meeting's people, subject, time, Teams, room, repeat (series only) and description are loaded, the panel turns yellow and reads "EDITING: <subject>", and the bar shows a yellow `EDIT` tag, with `S save` updating the meeting and `n new` leaving edit mode. If you moved the meeting, its original time stays visible ("was Mon 09 11:00-11:30").

- If the form holds input that loading would lose (new mode: people, subject, description or a repeat; edit mode: any change since loading), a confirm asks first: Enter overwrites, Esc keeps your input. `n` asks the same way before discarding changes.
- The meeting's own time does not count as a conflict for you, its attendees or its own room.
- The meeting's room is shown as chosen. Turning the room off removes it and clears the location; changing it replaces it. The remembered building, floor and exclusions are not touched.
- `S` re-checks the room, then updates the meeting; Graph sends the updated invitation to the attendees. The description is only rewritten if you changed it, and Teams is only added (switching it off is not applied).
- Repeat can be changed only when editing the whole series (`E`), which starts from the series' first day. A series with a pattern the TUI cannot express keeps it unless you set a new one.

## Commands

```sh
# who is this? (best match first)
meetings-manager resolve "alice"

# is someone free?
meetings-manager availability --name alice --start-time "2026-12-08 10:00" --end-time "2026-12-08 12:00"

# best mutually-free slots (Sun-Thu, you are always included)
meetings-manager free-slots --attendees alice,bob --duration 30 --days 5 --top 3

# create the meeting and send invites (preview first with --dry-run)
meetings-manager schedule --title "Sync" --start-time "2026-12-08 10:00" --duration 30 \
  --attendees alice,bob --dry-run

# ...and book a free room in your saved building (or a specific one with --room-id)
meetings-manager schedule --title "Sync" --start-time "2026-12-08 10:00" --duration 30 \
  --attendees alice,bob --room --dry-run

# rooms in your saved building that fit, best first, free or busy for the slot
meetings-manager rooms --start-time "2026-12-08 10:00" --duration 30 --seats 3

# change a meeting you organize: move it, change people, subject, description or room (Graph emails the update)
meetings-manager update --id <meeting-id> --start-time "2026-12-09 14:00" --room --dry-run

# open a prefilled Outlook Web draft instead (nothing is sent until you click Send)
meetings-manager compose --title "Sync" --start-time "2026-12-08 10:00" --attendees alice
```

`schedule` also takes `--room` / `--room-id`, `--location`, `--body` / `--body-file`, `--repeat daily|weekly|biweekly|monthly` with `--count` or `--until` (without either, the series ends 6 months minus a day out, since Outlook rejects longer ones), `--no-teams`, and `--json`. Run `meetings-manager <command> --help` for all options.

Rooms come from the building, preferred floor and exclusions saved in the TUI room setup (`P`); `--room` picks the free room on the preferred floor first, then the smallest that fits. For a series only the first occurrence is checked.

`update` takes the id of a meeting you organize. An occurrence id changes that date only; `--series` changes the whole series (only the time of day of `--start-time` is used). `--attendees` replaces the list. A booked room moves with the meeting, so it has to be free at the new time; `--room`, `--room-id` or `--no-room` replace or drop it. `--teams` adds a Teams link (removing one is not supported). Cancelling is not supported.

Names are fuzzy-matched. If one matches several people, the command exits with code 2 and lists them; retry with an email.

## Configuration

| Variable | Purpose |
|----------|---------|
| `OUTLOOK_CALENDAR_TENANT_ID` | Entra tenant (defaults to the built-in one) |
| `OUTLOOK_CALENDAR_CLIENT_ID` | app registration (defaults to the built-in one) |

The building, floor and excluded rooms chosen in the room setup are remembered in `~/.config/meetings-manager/config.json`.

Room buildings and floors come from Graph. Where the tenant leaves them unset, `src/rooms.json` (keyed by Graph room id) fills them in and wins over Graph's value. Edit it and rebuild when rooms change.

## MCP server

`meetings-manager mcp` runs an MCP server over stdio (logs go to stderr). Example client config: `{"command": "meetings-manager", "args": ["mcp"]}`.

Tools: `resolve_person`, `availability`, `free_slots`, `schedule_meeting` (with `room` / `room_id`), `list_meetings`, `find_rooms`, `update_meeting`. `schedule_meeting` sends real invitations when attendees are given, and `update_meeting` emails the update to the attendees (use `dry_run` to preview either). `list_meetings` returns the ids `update_meeting` takes. The server never starts a login: if you are not signed in, tools return an error asking you to run `meetings-manager login` in a terminal first. Ambiguous names return an error listing the candidates.

## Contributing

How to make a change, the QA levels (`./qa.sh`) and how to release: [CONTRIBUTING.md](CONTRIBUTING.md). The map of the code: [ARCHITECTURE.md](ARCHITECTURE.md).
