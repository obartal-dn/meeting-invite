// The docs keep up with the code: every CLI command and MCP tool is documented, the doc links resolve,
// and the docs follow the house rules in CONTRIBUTING.md ("Invariants").
mod common;
use common::*;
use std::path::Path;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const DOCS: &[&str] = &["README.md", "CONTRIBUTING.md", "ARCHITECTURE.md", "CLAUDE.md", "plugins/meetings-manager/skills/meetings-manager/SKILL.md"];

fn read(f: &str) -> String { std::fs::read_to_string(Path::new(ROOT).join(f)).unwrap_or_else(|e| panic!("{f}: {e}")) }

/// Subcommand names from `--help` (the indented lines under "Commands:").
fn commands() -> Vec<String> {
    let help = stdout(&run(&["--help"]));
    help.lines().skip_while(|l| !l.starts_with("Commands:")).skip(1).take_while(|l| l.starts_with("  "))
        .filter_map(|l| l.split_whitespace().next()).filter(|c| *c != "help").map(String::from).collect()
}

#[test]
fn readme_documents_every_command_and_tool() {
    let readme = read("README.md");
    for c in commands() {
        assert!(readme.contains(&format!("meetings-manager {c}")), "README.md has no `meetings-manager {c}` example");
    }
    let tools = Mcp::start().tools();
    let skill = read("plugins/meetings-manager/skills/meetings-manager/SKILL.md");
    for t in tools.iter().filter_map(|t| t["name"].as_str()) {
        assert!(readme.contains(&format!("`{t}`")), "README.md \"MCP server\" does not name `{t}`");
        assert!(skill.contains(&format!("`{t}`")), "the plugin SKILL.md does not name `{t}`");
    }
}

#[test]
fn architecture_names_every_module() {
    let arch = read("ARCHITECTURE.md");
    for e in std::fs::read_dir(Path::new(ROOT).join("src")).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        assert!(arch.contains(&format!("`{name}`")), "ARCHITECTURE.md \"Code map\" does not name src/{name}");
    }
}

#[test]
fn relative_links_resolve() {
    let link = |s: &str| -> Vec<String> {
        s.match_indices("](").filter_map(|(i, _)| s[i + 2..].split(')').next().map(String::from)).collect()
    };
    for f in DOCS {
        let dir = Path::new(ROOT).join(f).parent().unwrap().to_path_buf();
        for l in link(&read(f)) {
            if l.starts_with("http") || l.starts_with('#') || l.starts_with("mailto:") { continue; }
            let path = l.split('#').next().unwrap();
            assert!(dir.join(path).exists(), "{f}: broken link {l}");
        }
    }
}

#[test]
fn house_style() {
    for f in DOCS {
        let t = read(f);
        assert!(!t.contains('\u{2014}'), "{f}: em dash; use a short dash (-)");
    }
    for f in ["CONTRIBUTING.md", "ARCHITECTURE.md"] {
        assert!(read(f).lines().find(|l| !l.starts_with('#') && !l.trim().is_empty()).is_some_and(|l| l.starts_with("Purpose:")), "{f}: the first paragraph must start with `Purpose:`");
    }
}
