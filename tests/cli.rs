// The CLI as a user sees it, without touching Microsoft Graph: help, argument checks and exit codes.
// Every case here fails in clap or in local parsing, before any token is requested.
mod common;
use common::*;

const COMMANDS: &[&str] = &["availability", "schedule", "update", "rooms", "resolve", "free-slots", "compose", "mcp", "login"];

#[test]
fn every_command_has_help() {
    let top = run(&["--help"]);
    assert!(top.status.success());
    for c in COMMANDS {
        assert!(stdout(&top).contains(c), "top-level help does not list `{c}`");
        let o = run(&[c, "--help"]);
        assert!(o.status.success(), "`{c} --help` failed: {}", stderr(&o));
    }
}

#[test]
fn version_matches_cargo() {
    let o = run(&["--version"]);
    assert_eq!(stdout(&o).trim(), format!("meetings-manager {}", env!("CARGO_PKG_VERSION")));
}

/// clap rejects these (exit 2) before anything reaches Graph.
#[test]
fn conflicting_flags_are_rejected() {
    let cases: &[&[&str]] = &[
        &["schedule", "--title", "t", "--start-time", "2030-01-06 10:00", "--duration", "30", "--room", "--room-id", "x"],
        &["schedule", "--title", "t", "--start-time", "2030-01-06 10:00", "--duration", "30", "--count", "3"], // --count needs --repeat
        &["update", "--id", "x", "--room", "--no-room"],
        &["update", "--id", "x", "--room-id", "y", "--no-room"],
        &["update", "--id", "x", "--room", "--room-id", "y"],
        &["update"], // --id is required
    ];
    for args in cases {
        let o = run(args);
        assert_eq!(o.status.code(), Some(2), "expected a usage error for {args:?}, got {:?}: {}", o.status.code(), stderr(&o));
    }
}

#[test]
fn bad_time_and_duration_fail_before_graph() {
    let o = run(&["schedule", "--title", "t", "--start-time", "tomorrow", "--duration", "30", "--dry-run"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!stderr(&o).is_empty());
    let o = run(&["free-slots", "--attendees", "a@b.c", "--duration", "45"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("multiple of 30"), "{}", stderr(&o));
}
