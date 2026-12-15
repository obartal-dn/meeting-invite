# meetings-manager

Outlook / Microsoft 365 calendar tool in Rust: a TUI, one-shot CLI commands and an MCP server over the same Microsoft Graph layer.

## How to contribute

[CONTRIBUTING.md](CONTRIBUTING.md) is the source of truth for making a change: what to read, the steps to choose from (understand, plan, build, test, check live, check by hand, document) and when each pays off, the invariants every change keeps (never email people while testing, sending tools warn and dry-run, the MCP server never prompts, privacy, per-call scopes, current-state docs, honest reports), the QA levels (`./qa.sh`), commits and PRs, and releasing. Read it before changing anything. [ARCHITECTURE.md](ARCHITECTURE.md) is the map of the code.

## Build, test, run

- Build and install into `bin/`: `./build.sh`.
- QA: `./qa.sh` (quick: build, unit, cli, clippy) or `./qa.sh full` (adds the live checks and the TUI tests in herdr, on your calendar, read-only and dry runs); levels and when to run each in [CONTRIBUTING.md](CONTRIBUTING.md) "QA".
- Release: `./release.sh X.Y.Z`, when and how in [CONTRIBUTING.md](CONTRIBUTING.md) "Releasing".
- Commands, TUI keys and MCP tools: [README.md](README.md).

## Docs

- [CONTRIBUTING.md](CONTRIBUTING.md) - how a change is made: steps, invariants, QA, commits and PRs, releasing (the source of truth).
- [ARCHITECTURE.md](ARCHITECTURE.md) - map of the code: front ends, modules, data flow, Graph scopes, storage, distribution, tests.
- [README.md](README.md) - install, TUI, commands, configuration, MCP server.
- [plugins/meetings-manager/skills/meetings-manager/SKILL.md](plugins/meetings-manager/skills/meetings-manager/SKILL.md) - how an agent uses the MCP tools.
