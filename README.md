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

The token is cached in `~/.cache/meetings-manager/`.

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
| arrows | move the time slot |
| `+` / `-` | longer / shorter meeting |
| `e` | edit the meeting under the grid cursor (only meetings you organize). On a recurring meeting this edits that one occurrence |
| `E` | edit the whole series of the meeting under the cursor |
| `n` | in edit mode, leave it and start a blank new meeting |
| `S` | send the invite (in edit mode: update the meeting) |
| `q` | quit |

### Editing a meeting

The Meeting panel says which mode you are in. Composing a new meeting it is titled "Meeting - new" and the bottom bar shows `NORMAL`. Move the grid cursor onto one of your meetings (the status line under the grid then says "your meeting, press e to edit") and press `e`: the meeting's people, subject, time, Teams, room, repeat (series only) and description are loaded, the panel turns yellow and reads "EDITING: <subject>", and the bar shows a yellow `EDIT` tag with `S update meeting`. If you moved the meeting, its original time stays visible ("was Mon 09 11:00-11:30").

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

# open a prefilled Outlook Web draft instead (nothing is sent until you click Send)
meetings-manager compose --title "Sync" --start-time "2026-12-08 10:00" --attendees alice
```

`schedule` also takes `--location`, `--body` / `--body-file`, `--repeat daily|weekly|biweekly|monthly` with `--count` or `--until` (without either, the series ends 6 months minus a day out, since Outlook rejects longer ones), `--no-teams`, and `--json`. Run `meetings-manager <command> --help` for all options.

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

Tools: `resolve_person`, `availability`, `free_slots`, `schedule_meeting`, `list_meetings`. `schedule_meeting` sends real invitations when attendees are given (use `dry_run` to preview). The server never starts a login: if you are not signed in, tools return an error asking you to run `meetings-manager login` in a terminal first. Ambiguous names return an error listing the candidates.
