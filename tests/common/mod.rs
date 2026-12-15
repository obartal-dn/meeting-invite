// Shared helpers for the integration tests: run the built binary, and talk MCP to `meetings-manager mcp` over stdio.
#![allow(dead_code)] // each test file uses a different part
pub mod herdr;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub const BIN: &str = env!("CARGO_BIN_EXE_meetings-manager");

/// Run the binary with `args`, no stdin.
pub fn run(args: &[&str]) -> Output {
    Command::new(BIN).args(args).stdin(Stdio::null()).output().expect("run meetings-manager")
}

pub fn stdout(o: &Output) -> String { String::from_utf8_lossy(&o.stdout).into_owned() }
pub fn stderr(o: &Output) -> String { String::from_utf8_lossy(&o.stderr).into_owned() }

/// The tools that email other people. The live tests may call them only with dry_run = true.
pub const SENDING_TOOLS: &[&str] = &["schedule_meeting", "update_meeting"];

/// An MCP session with a fresh `meetings-manager mcp` process (killed on drop).
pub struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl Mcp {
    pub fn start() -> Mcp {
        let mut child = Command::new(BIN).arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start mcp");
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(l).is_err() { break; }
            }
        });
        let mut m = Mcp { child, stdin, lines, next_id: 1 };
        let init = m.request("initialize", json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "qa", "version": "0"}}));
        assert!(init.get("result").is_some(), "initialize failed: {init}");
        m.notify("notifications/initialized");
        m
    }

    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str) { self.send(json!({"jsonrpc": "2.0", "method": method})); }

    /// One request; waits up to 60 s for the response with the same id.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let l = self.lines.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| panic!("no response to {method} within 60 s"));
            let v: Value = serde_json::from_str(&l).unwrap_or_else(|e| panic!("stdout is not JSON-RPC ({e}): {l}"));
            if v["id"] == id { return v; }
        }
    }

    /// tools/list → the tools array.
    pub fn tools(&mut self) -> Vec<Value> {
        self.request("tools/list", json!({}))["result"]["tools"].as_array().cloned().expect("tools/list result")
    }

    /// tools/call → (is_error, text of the first content item).
    pub fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let res = &r["result"];
        assert!(res.is_object(), "tools/call {name} returned no result: {r}");
        (res["isError"] == true, res["content"][0]["text"].as_str().unwrap_or_default().to_string())
    }

    /// Like `call`, but refuses to send: a sending tool must carry dry_run = true. Use this in the live tests.
    pub fn call_safe(&mut self, name: &str, args: Value) -> (bool, String) {
        if SENDING_TOOLS.contains(&name) {
            assert_eq!(args["dry_run"], true, "{name} without dry_run=true would email real people");
        }
        self.call(name, args)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
