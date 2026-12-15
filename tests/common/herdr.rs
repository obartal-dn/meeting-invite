// Drive the TUI in a real terminal: a private headless herdr session (https://herdr.dev) per test, a pane
// running the built binary, keys in, screen text out. The session is stopped and deleted on drop, so the
// user's own herdr sessions are never touched.
//
// SAFETY: in the TUI, capital S sends the invitation (or saves an edit to a real meeting). `keys` and `text`
// refuse it, so a test can never email anyone.
// PRIVACY: the screen shows the signed-in user's calendar. Assert on the TUI's own frame (titles, labels,
// shortcut bar), never on meeting content; on a failure the screen goes to a git-ignored file under
// target/qa/, not into the panic message (which ends up in the QA report).
use serde_json::Value;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub fn available() -> bool {
    Command::new("herdr").arg("--version").output().is_ok_and(|o| o.status.success())
}

pub struct Herdr {
    session: String,
    server: Child,
}

impl Herdr {
    /// A fresh session with its own headless server.
    pub fn start() -> Herdr {
        assert!(available(), "herdr is not installed: `brew install herdr` (CONTRIBUTING.md \"QA\")");
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let session = format!("mm-qa-{}-{nanos}", std::process::id());
        let server = Command::new("herdr").args(["--session", &session, "server"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("start herdr server");
        let h = Herdr { session, server };
        let t0 = Instant::now();
        while h.try_cmd(&["workspace", "list"]).is_err() {
            assert!(t0.elapsed() < Duration::from_secs(15), "herdr server for {} did not come up", h.session);
            std::thread::sleep(Duration::from_millis(200));
        }
        h
    }

    /// stdout of one herdr command in this session.
    fn raw(&self, args: &[&str]) -> Result<String, String> {
        let o = Command::new("herdr").arg("--session").arg(&self.session).args(args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).into_owned()); }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// A control command; they answer JSON.
    fn try_cmd(&self, args: &[&str]) -> Result<Value, String> {
        self.raw(args).map(|t| serde_json::from_str(&t).unwrap_or(Value::Null))
    }

    fn cmd(&self, args: &[&str]) -> Value {
        self.try_cmd(args).unwrap_or_else(|e| panic!("herdr {args:?}: {e}"))
    }

    /// The root pane of a new workspace (120 x 40 on a headless server).
    pub fn pane(&self) -> Pane<'_> {
        let v = self.cmd(&["workspace", "create", "--cwd", env!("CARGO_MANIFEST_DIR"), "--label", "qa", "--no-focus"]);
        Pane { h: self, id: v["result"]["root_pane"]["pane_id"].as_str().expect("root pane id").to_string() }
    }
}

impl Drop for Herdr {
    fn drop(&mut self) {
        let _ = self.try_cmd(&["server", "stop"]);
        let _ = self.server.wait();
        let _ = Command::new("herdr").args(["session", "delete", &self.session]).output();
    }
}

pub struct Pane<'a> {
    h: &'a Herdr,
    pub id: String,
}

impl Pane<'_> {
    /// Type a shell command and Enter.
    pub fn run(&self, command: &str) { self.h.cmd(&["pane", "run", &self.id, command]); }

    /// Start the built binary (not the installed one) in this pane.
    pub fn start_tui(&self) { self.run(env!("CARGO_BIN_EXE_meetings-manager")); }

    /// Logical keys: `esc`, `enter`, `up`, `right`, `ctrl+c`, single characters.
    pub fn keys(&self, keys: &[&str]) {
        for k in keys {
            assert!(!matches!(*k, "S" | "shift+s" | "shift+S"), "S sends invitations from the TUI; tests must never press it");
        }
        let mut args = vec!["pane", "send-keys", &self.id];
        args.extend(keys);
        self.h.cmd(&args);
        std::thread::sleep(Duration::from_millis(400)); // let the TUI redraw
    }

    /// Literal text, no Enter. No capital S (see SAFETY above): lower-case text only.
    pub fn text(&self, t: &str) {
        assert!(!t.contains('S'), "no capital S in typed text: in the wrong mode it sends invitations");
        self.h.cmd(&["pane", "send-text", &self.id, t]);
        std::thread::sleep(Duration::from_millis(400));
    }

    /// The rendered viewport as plain text (`pane read` prints the text itself, not JSON).
    pub fn screen(&self) -> String {
        self.h.raw(&["pane", "read", &self.id, "--source", "visible"]).unwrap_or_else(|e| panic!("herdr pane read: {e}"))
    }

    /// (columns, rows) of this pane.
    pub fn size(&self) -> (u64, u64) {
        let v = self.h.cmd(&["pane", "layout", "--pane", &self.id]);
        let p = v["result"]["layout"]["panes"].as_array().and_then(|ps| ps.iter().find(|p| p["pane_id"] == self.id.as_str()).cloned()).expect("pane in layout");
        (p["rect"]["width"].as_u64().unwrap(), p["rect"]["height"].as_u64().unwrap())
    }

    /// A new pane to the right of this one (halves its width).
    pub fn split_right(&self) -> Pane<'_> {
        let v = self.h.cmd(&["pane", "split", &self.id, "--direction", "right", "--cwd", env!("CARGO_MANIFEST_DIR"), "--no-focus"]);
        Pane { h: self.h, id: v["result"]["pane"]["pane_id"].as_str().expect("split pane id").to_string() }
    }

    /// The names (argv0, base name) of the pane's foreground processes. The TUI can briefly have a child in the
    /// foreground group (`/usr/bin/security` reading the keychain), so check membership, not the first entry.
    pub fn foreground(&self) -> Vec<String> {
        let v = self.h.cmd(&["pane", "process-info", "--pane", &self.id]);
        v["result"]["process_info"]["foreground_processes"].as_array().into_iter().flatten()
            .filter_map(|p| p["argv0"].as_str().map(|a| a.rsplit('/').next().unwrap_or(a).to_string())).collect()
    }

    /// Whether meetings-manager is running in the foreground of this pane.
    pub fn tui_running(&self) -> bool { self.foreground().iter().any(|n| n == "meetings-manager") }

    /// Poll the screen until `pred` holds or `secs` pass; on a timeout save the screen and fail with `what`.
    pub fn wait_for(&self, what: &str, secs: u64, pred: impl Fn(&str) -> bool) -> String {
        let t0 = Instant::now();
        loop {
            let s = self.screen();
            if pred(&s) { return s; }
            if t0.elapsed() > Duration::from_secs(secs) { self.fail(what, &s); }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Wait until `needle` is on screen.
    pub fn expect(&self, needle: &str, secs: u64) -> String { self.wait_for(&format!("`{needle}` on screen"), secs, |s| s.contains(needle)) }

    /// Wait until `needle` is gone from the screen.
    pub fn expect_gone(&self, needle: &str, secs: u64) -> String { self.wait_for(&format!("`{needle}` gone from the screen"), secs, |s| !s.contains(needle)) }

    pub fn fail(&self, what: &str, screen: &str) -> ! {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/qa");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(format!("tui-{}.txt", std::thread::current().name().unwrap_or("test").replace("::", "-")));
        let _ = std::fs::write(&file, screen);
        panic!("expected {what}; the screen is saved to {} (it shows your calendar: do not paste it into a PR)", file.display());
    }
}
