# Contributing

Purpose: the source of truth for how a change is made in this repo, by a person or an agent: what to read, the steps to choose from and when each pays off, the rules every change keeps, the QA levels, and how a change is committed, proposed and released.

The workflow is not fixed. Whoever makes the change (usually an agent) decides which steps it needs: a typo fix needs none of them, a new MCP tool needs most. This file gives each step its inputs and the criteria for choosing it. The "Invariants" are the only rules with no exceptions.

## What to read

| Need | Read |
|---|---|
| The map of the code: front ends, modules, Graph calls and scopes, storage, tests | [ARCHITECTURE.md](ARCHITECTURE.md) |
| What the user sees: install, TUI keys and layout, commands, MCP tools, configuration | [README.md](README.md) |
| How an agent is told to use the MCP tools | [plugins/meetings-manager/skills/meetings-manager/SKILL.md](plugins/meetings-manager/skills/meetings-manager/SKILL.md) |
| Known gaps and limits | "Known gaps" below |

## Steps to choose from

Pick the steps the change needs, in this order.

### Understand

When: always, scaled to the change. Read the code you touch and its tests (ARCHITECTURE.md "Code map" says where), and the README section that describes the behaviour. For a bug, reproduce it first with a read-only command or a dry run (`--dry-run`, `dry_run: true`) and keep the output: it becomes the test.

### Plan

When: the change touches more than one front end (TUI, CLI, MCP), adds or changes a CLI flag or an MCP tool or parameter, adds a Graph scope or endpoint, changes what is sent to Graph for an existing operation (the `event_json` payload), or has more than one reasonable design. Skip it when the change is local and its shape is obvious.

Inputs for a plan:
- Where the concern lives and which front ends share it: [ARCHITECTURE.md](ARCHITECTURE.md) "Front ends" and "Code map". Logic used by both the CLI and MCP goes in `main.rs` next to `create_from_args` / `update_from_args`; an MCP tool stays a thin wrapper.
- What Graph does with the request: ARCHITECTURE.md "Data flow" and "Graph scopes". A new scope can need tenant admin consent; say why it is needed or find a way without it.
- The Graph limits that shape designs: getSchedule works in 30-minute intervals and rejects a shorter window; parallel calls on one mailbox get `429` (no retry yet); creating or patching an event emails the attendees at once, with no draft.
- What the TUI already does: it often has the logic a new CLI or MCP feature needs (rooms and edits were both TUI-only before they were exposed).
- The tests that will prove it, by level ("QA"), and what only a live check can show.

A plan names the files to change, the tests, the live checks, and the questions only the user can answer (product behaviour, a new scope). Decide the rest.

### Build

- Keep to the patterns of the module you touch. The code is not `rustfmt`-formatted: match the surrounding style and never run `cargo fmt` over whole files (it would bury the change in a diff of hundreds of lines).
- A new CLI flag: add it to the args struct with a `///` help line and clap `conflicts_with` / `requires` where they apply. If MCP exposes the same operation, add the field to the tool's args struct too.
- A new MCP tool: one `#[tool]` method and one args struct in `mcp.rs`; every field gets a `///` comment (it is the description the agent sees). Add it to `TOOLS` in `tests/mcp.rs`, the README "MCP server" list, the plugin SKILL.md and ARCHITECTURE.md.
- Keep Graph-free logic in pure functions (like `event_json`, `find_slots`, `slot_window`) so unit tests can reach it without the network.
- Work in a worktree when another change is in flight: `git worktree add ../meeting-invite-<name> -b <name>`.

### Test

When: every change that alters behaviour. Add or change a test at the level that sees the behaviour (table in "QA"); a bug fix comes with a test that fails without the fix.

### Check live

When: the change sends something different to Graph, reads new Graph data, or depends on the real tenant (rooms, people search, recurrence, time zones). Run `./qa.sh live`, and try the exact case by hand with `--dry-run` or `dry_run: true`. Live dry runs are what found two problems in the room booking change that no offline test could: a 25-minute meeting failed the room check (fixed), and parallel callers hit `429` (open, see "Known gaps"). When the change can only be proven by sending (for example the PATCH body Graph accepts), send it to a meeting you organize with no other attendees, or to a test event on your own calendar, and say so in the PR.

### Check by hand

When: the change shows in the TUI in a way `./qa.sh tui` does not cover. The `tui` level drives the real TUI in a terminal (its frame, the subject and length fields, the only-mine toggle, the cursor, the too-small notice, quitting); add a test there for what the change does. What it cannot reach goes by hand: anything that needs a specific meeting under the cursor (edit mode `e` / `E`), the people picker's suggestions, the room modal (`P` writes the saved room setup), sending, and how it looks in a real terminal and font. Run `meetings-manager` in a terminal of at least 100 x 14 and walk through the change.

### Document

When: always, for behaviour. Update the README section the change makes wrong, the plugin SKILL.md when an MCP tool or its use changes, and ARCHITECTURE.md when a module, front end, Graph call, scope or storage place changes. `tests/docs.rs` checks that every command and tool is documented and every module mapped.

## Invariants

- **Never email people while developing or testing.** `schedule_meeting` / `schedule` and `update_meeting` / `update` send real invitations and updates the moment they run, and so does `S` in the TUI. Use dry runs; in live tests use `Mcp::call_safe`, which refuses a sending tool without `dry_run: true`; in TUI tests use the herdr `Pane` helper, which refuses `S`. A real send only on a meeting with no attendees but you, as in "Check live".
- **Sending tools say so.** An MCP tool that emails people starts its warning with `WARNING`, offers an optional `dry_run`, and its dry run returns what would be sent (`tests/mcp.rs` checks the first two).
- **The MCP server never prompts.** stdout is the protocol: nothing else may print there. It never starts a login (`auth::NON_INTERACTIVE`); it returns an error that says to run `meetings-manager login`.
- **Privacy.** Never print, log or commit a token. Calendar content (subjects, attendee addresses, meeting ids, bodies) from a real account does not go into committed files, test fixtures or PR text; tests read it at run time and assert on shape. Synthetic data in unit tests uses made-up names and `@x`-style addresses.
- **Scopes are per call.** Request the narrowest scope constant for each Graph call (`auth.rs`); a new scope is a plan-level decision.
- **Docs describe the current state only.** No "previously", "now", "no longer" or other history wording; history lives in git. No em dashes; use short dashes (`-`).
- **Report what was run, honestly.** The PR carries the QA report and says which live and manual checks were done and which were not.

## QA

`./qa.sh [levels or presets]` runs the levels below, prints a markdown report to paste into the PR, and saves it to `target/qa/<UTC time>.md`. It exits 1 if any level fails.

| Level | Runs | Time | Needs |
|---|---|---|---|
| `build` | `cargo build --release`; fails on any compiler warning | 5 s (30 s clean) | Rust |
| `unit` | `cargo test --bins`: the `#[cfg(test)]` modules in `src/` | 1 s | Rust |
| `cli` | every `tests/*.rs` except `live`: the binary's CLI, the MCP contract over stdio, the docs checks | 3 s | Rust |
| `clippy` | `cargo clippy`, compared with `tests/clippy-baseline.txt` | 5 s | Rust with clippy |
| `live` | `tests/live.rs` (`#[ignore]` tests), one at a time: read-only calls and dry runs on your calendar | 15 s | `meetings-manager login`; a room building for the room test |
| `tui` | `tests/tui.rs` (`#[ignore]` tests), one at a time: the real TUI in a private headless [herdr](https://herdr.dev) session per test, keys in, screen text out; it loads your calendar read-only | 25 s | `brew install herdr`, `meetings-manager login`. Without herdr the level reports `skip` |

Presets: `quick` (the default) = `build unit cli clippy`; `full` = `quick` + `live` + `tui`.

Which level to run is a choice by what the change touches:
- docs only: `cli` (it includes the docs checks);
- `slots.rs`, `event_json`, recurrence, parsing: `unit` while working;
- CLI flags or MCP tools and parameters: `cli`;
- anything that changes a Graph request or reads new Graph data: `live`;
- `tui.rs`: `unit` while working, `tui` before the PR, plus "Check by hand" for what `tui` cannot reach;
- a PR: `full`, unless the change is docs only or you cannot sign in (then say so in the PR).

Live tests skip, with a `skip:` note in the report, when the calendar lacks what they need (no meeting you organize in the next two weeks, no room building). A skip is not a pass for the behaviour it would have checked; say so in the PR when it matters.

The clippy baseline lists warnings that already exist, one `<file> | <message>` per warning. The level fails only on a warning not listed and reports listed ones that are gone. Fixing one means deleting its line in the same change; `./qa.sh clippy --update-baseline` rewrites the file, and its diff shows in review. Never add a line to hide a warning the change causes.

Adding tests:
- Unit: a `#[cfg(test)]` module next to the code.
- CLI: `tests/cli.rs`, through `common::run`; only cases that fail or finish before any Graph call.
- MCP: `tests/mcp.rs`, through `common::Mcp` (`tools()`, `call()`); offline cases only: tools/list, argument errors that the tool rejects before Graph.
- Docs: `tests/docs.rs`.
- Live: `tests/live.rs`, `#[ignore = "live: ..."]`, through `Mcp::call_safe`; take the data from your calendar at run time, skip with `eprintln!("skip: ...")` when it is missing, and assert on shape, never on a real name or subject.
- TUI: `tests/tui.rs`, `#[ignore = "tui: ..."]`, through `common::herdr`: `Herdr::start()` (a private session, stopped and deleted on drop), `pane()`, `start_tui()`, `keys(&[..])` (logical keys: `esc`, `enter`, `right`, `+`), `text(..)`, `expect` / `expect_gone` / `wait_for` on the screen. Assert on the TUI's own frame (titles, labels, the shortcut bar, the shape of the cursor line), never on meeting content: the screen shows the real calendar. A failed expectation saves the screen under `target/qa/` instead of printing it; don't paste that file anywhere. A headless pane is 120 x 40; `split_right()` makes a narrower one. Never control the user's own herdr session.
- A new `tests/<area>.rs` file is picked up by the `cli` level automatically (only its tests that are not `#[ignore]`).

There is no CI: QA runs on a developer machine, by the author of the change, at the levels the change needs, and the PR carries the report.

## Known gaps

- No retry on Graph `429 ApplicationThrottled`; parallel callers on one mailbox fail.
- Cancelling a meeting, and removing a Teams link, are not supported (CLI, MCP or TUI).
- A room is checked free on the first occurrence of a new series only, and on the given occurrence's date when a series moves.
- The TUI tests cannot reach edit mode, the people picker, the room modal or sending (see "Check by hand"), and the TUI has no offline mode, so they need a signed-in account.

## Commits and pull requests

- One concern per branch and PR.
- An agent ends the commit message with a `Co-Authored-By:` line naming the model that wrote the change, for example `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- The PR body says: what and why; the QA report from `./qa.sh`; the live and manual checks done and not done; anything left for the maintainer to decide.

## Releasing

Colleagues install through brew (`vitalybe/tap/meetings-manager`), which builds from a tagged tarball. Code on `main` is not visible to them until a release is cut.

Every time a commit or merge lands on `main` that changes `src/`, `Cargo.toml` or `Cargo.lock`, the maintainer releases it without asking:

1. Pick the next version: patch for fixes and small changes, minor for new commands or features.
2. Run `./release.sh X.Y.Z` from a clean `main`. It bumps `Cargo.toml`, tags `vX.Y.Z`, pushes, and updates the formula (url and sha256) in `vitalybe/homebrew-tap`. It needs push access to both repos and the `vitalybe-github` SSH host alias.
3. Report the new version.

Docs-only changes (README, CONTRIBUTING.md, ARCHITECTURE.md, CLAUDE.md) and test-only changes (`tests/`, `qa.sh`) do not need a release.
