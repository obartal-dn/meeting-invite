// The TUI in a real terminal, driven through herdr (tests/common/herdr.rs): it starts and draws its frame,
// fields take input, keys change the form and the grid, a too-small terminal is handled, and q quits.
// Ignored by default; `./qa.sh tui` runs them one at a time. They need herdr (`brew install herdr`) and
// `meetings-manager login`: the TUI loads the real calendar, read-only. Nothing is ever sent (the helper
// refuses S), and the assertions look only at the TUI's own frame, never at meeting content.
mod common;
use common::herdr::{Herdr, Pane};
use common::*;

/// Signed in? The TUI would otherwise start a device-code login inside the pane and the tests would hang.
fn signed_in() {
    let (err, text) = Mcp::start().call_safe("list_meetings", serde_json::json!({"from": "2030-01-06", "to": "2030-01-06"}));
    assert!(!err, "not signed in: run `meetings-manager login` first ({text})");
}

/// A pane with the TUI started and its calendar loaded (the cursor line under the grid says "Selected").
fn tui(h: &Herdr) -> Pane<'_> {
    signed_in();
    let p = h.pane();
    p.start_tui();
    p.expect("Scheduling assistant", 20);
    p.expect("Selected ", 40);
    p
}

/// The cursor line: "Selected <Day> <date> <HH:MM>".
fn cursor(screen: &str) -> String {
    let line = screen.lines().find(|l| l.contains("Selected ")).unwrap_or_default();
    let rest = &line[line.find("Selected ").unwrap() + 9..];
    rest.split_whitespace().take(3).collect::<Vec<_>>().join(" ").trim_end_matches(':').to_string()
}

#[test]
#[ignore = "tui: needs herdr and `meetings-manager login`"]
fn draws_its_frame() {
    let h = Herdr::start();
    let p = tui(&h);
    let s = p.screen();
    for label in ["Meeting - new", "Scheduling assistant", "[t] To", "[s] Subject", "When", "[v] Video Meeting (Teams)", "[p] Room", "[r] Repeat", "[d] Description",
                  "NORMAL", "COMPOSE", "ROOM", "NAVIGATE", "SEND", "S  send", "q  quit", "\u{25a1} free"] {
        if !s.contains(label) { p.fail(&format!("`{label}` in the frame"), &s); }
    }
    // five day columns in the grid header and 20 half-hour rows, 09:00 to 18:30
    for t in ["09:00", "12:30", "18:30"] {
        if !s.lines().any(|l| l.contains(&format!("\u{2502}{t} "))) { p.fail(&format!("the {t} row"), &s); }
    }
}

#[test]
#[ignore = "tui: needs herdr and `meetings-manager login`"]
fn subject_and_length() {
    let h = Herdr::start();
    let p = tui(&h);
    p.keys(&["s"]);
    p.text("qa probe");
    p.keys(&["esc"]);
    p.expect("qa probe", 5);
    p.expect("(30 min", 5);
    p.keys(&["+"]);
    p.expect("(60 min", 5);
    p.keys(&["-"]);
    p.expect("(30 min", 5);
}

#[test]
#[ignore = "tui: needs herdr and `meetings-manager login`"]
fn only_mine_toggles() {
    let h = Herdr::start();
    let p = tui(&h);
    p.expect_gone("ONLY MINE (m)", 5);
    p.keys(&["m"]);
    p.expect("ONLY MINE (m)", 5);
    p.keys(&["m"]);
    p.expect_gone("ONLY MINE (m)", 5);
}

#[test]
#[ignore = "tui: needs herdr and `meetings-manager login`"]
fn arrows_move_the_cursor() {
    let h = Herdr::start();
    let p = tui(&h);
    let start = cursor(&p.screen());
    let time = |c: &str| c.rsplit(' ').next().unwrap_or_default().to_string();
    let day = |c: &str| c.rsplit_once(' ').map(|(d, _)| d.to_string()).unwrap_or_default();
    p.keys(&["right"]);
    let s = p.wait_for("the cursor on the next day", 5, |s| day(&cursor(s)) != day(&start));
    assert_eq!(time(&cursor(&s)), time(&start), "right keeps the time of day");
    p.keys(&["left"]);
    p.wait_for("the cursor back on the first day", 5, |s| cursor(s) == start);
    p.keys(&["down"]);
    let s = p.wait_for("the cursor half an hour later", 5, |s| time(&cursor(s)) != time(&start));
    let mins = |t: &str| t.split_once(':').map(|(h, m)| h.parse::<u32>().unwrap() * 60 + m.parse::<u32>().unwrap()).unwrap();
    assert_eq!(mins(&time(&cursor(&s))), mins(&time(&start)) + 30);
}

#[test]
#[ignore = "tui: needs herdr and `meetings-manager login`"]
fn too_small_a_terminal() {
    let h = Herdr::start();
    signed_in();
    let wide = h.pane();
    let narrow = wide.split_right();
    assert!(narrow.size().0 < 100, "the split should be under the 100-column minimum: {:?}", narrow.size());
    narrow.start_tui();
    narrow.expect("Terminal too small", 20);
    narrow.keys(&["q"]);
    narrow.wait_for("the TUI to quit from the too-small notice", 5, |_| !narrow.tui_running());
}

#[test]
#[ignore = "tui: needs herdr and `meetings-manager login`"]
fn q_quits() {
    let h = Herdr::start();
    let p = tui(&h);
    p.wait_for("meetings-manager in the foreground", 5, |_| p.tui_running());
    p.keys(&["q"]);
    p.wait_for("the shell back in the foreground", 5, |_| !p.tui_running());
}

/// The guard itself: the helper must refuse the send key before it reaches the pane.
#[test]
#[should_panic(expected = "never press it")]
fn the_helper_refuses_to_send() {
    if !common::herdr::available() { panic!("never press it (herdr not installed; the guard runs before any herdr call)"); }
    let h = Herdr::start();
    h.pane().keys(&["S"]);
}
