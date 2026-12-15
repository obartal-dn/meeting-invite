// The MCP server's contract, offline: the protocol works on stdio, the tool set and the safety wording of the
// tools that email people. tools/list needs no login, so this runs anywhere.
mod common;
use common::*;
use serde_json::Value;

const TOOLS: &[&str] = &["resolve_person", "availability", "free_slots", "schedule_meeting", "list_meetings", "find_rooms", "update_meeting"];

fn by_name<'a>(tools: &'a [Value], name: &str) -> &'a Value {
    tools.iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("tool {name} missing"))
}

fn params(t: &Value) -> Vec<String> {
    t["inputSchema"]["properties"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

fn required(t: &Value) -> Vec<String> {
    t["inputSchema"]["required"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
}

#[test]
fn lists_exactly_the_documented_tools() {
    let tools = Mcp::start().tools();
    let mut names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    names.sort();
    let mut want = TOOLS.to_vec();
    want.sort();
    assert_eq!(names, want, "the MCP tool set changed: update TOOLS here, README.md and ARCHITECTURE.md");
}

/// Tools that email people must say so and offer a dry run (CONTRIBUTING.md "Invariants").
#[test]
fn sending_tools_warn_and_have_dry_run() {
    let tools = Mcp::start().tools();
    for name in SENDING_TOOLS {
        let t = by_name(&tools, name);
        assert!(t["description"].as_str().unwrap_or_default().contains("WARNING"), "{name}: description must start the warning with WARNING");
        assert!(params(t).contains(&"dry_run".to_string()), "{name}: needs a dry_run parameter");
        assert!(!required(t).contains(&"dry_run".to_string()), "{name}: dry_run must be optional");
    }
}

#[test]
fn every_parameter_is_described() {
    for t in Mcp::start().tools() {
        for (p, s) in t["inputSchema"]["properties"].as_object().into_iter().flatten() {
            assert!(s["description"].as_str().is_some_and(|d| !d.is_empty()), "{}.{p} has no description (a /// doc comment on the field)", t["name"]);
        }
    }
}

#[test]
fn required_parameters() {
    let tools = Mcp::start().tools();
    let req = |n: &str| { let mut r = required(by_name(&tools, n)); r.sort(); r };
    assert_eq!(req("schedule_meeting"), ["duration", "start_time", "title"]);
    assert_eq!(req("update_meeting"), ["id"]);
    assert_eq!(req("find_rooms"), ["start_time"]);
    assert_eq!(req("list_meetings"), ["from", "to"]);
}

/// Argument errors come back as tool errors (isError), not as a crashed server.
#[test]
fn bad_arguments_are_tool_errors() {
    let mut m = Mcp::start();
    let (err, text) = m.call("update_meeting", serde_json::json!({"id": "x", "room": true, "no_room": true, "dry_run": true}));
    assert!(err && text.contains("no_room"), "{text}");
    let (err, text) = m.call("schedule_meeting", serde_json::json!({"title": "t", "start_time": "2030-01-06 10:00", "duration": "30", "room": true, "room_id": "r", "dry_run": true}));
    assert!(err && text.contains("room_id"), "{text}");
    let (err, text) = m.call("list_meetings", serde_json::json!({"from": "soon", "to": "2030-01-06"}));
    assert!(err && text.contains("Invalid date"), "{text}");
    // the server is still alive after the errors
    assert_eq!(m.tools().len(), TOOLS.len());
}
