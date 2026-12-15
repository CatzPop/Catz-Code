//! New-project setup: the .md files we manage projects with, plus a per-project default model.
//! Never overwrites an existing file.
use std::path::Path;

/// (label, default model alias, what the project's CLAUDE.md says about the work)
pub const KINDS: [(&str, &str, &str); 6] = [
    ("Software / app", "opus", "Software project. Read the code you will change and what calls it; follow the patterns already there. Run the project's checks before calling a task done."),
    ("Game", "sonnet", "Game project. Keep gameplay logic, UI and data separate; test in the engine, not just by reading code."),
    ("Website / frontend", "sonnet", "Website / frontend project. Check layout in a real render before saying a visual change works."),
    ("Writing / docs", "sonnet", "Writing project. Keep the voice consistent with what exists; edit in place instead of rewriting."),
    ("Research / planning", "opus", "Research and planning project. Label guesses as guesses; keep sources next to claims."),
    ("Scripts / small tools", "haiku", "Small scripts and tools. Keep changes minimal; no new dependencies without a reason."),
];

fn put(root: &Path, rel: &str, text: &str, made: &mut Vec<String>) {
    use std::io::Write;
    let p = root.join(rel);
    if let Some(d) = p.parent() { if std::fs::create_dir_all(d).is_err() { return; } }
    // create_new: a file that exists (or appears meanwhile) is never overwritten.
    let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&p) else { return };
    if f.write_all(text.as_bytes()).is_ok() { made.push(rel.into()); }
}

/// Creates the folder if needed and writes the starter files. Returns the files it wrote.
pub fn generate(path: &str, name: &str, kind: usize, desc: &str, model: &str) -> Vec<String> {
    let root = Path::new(path);
    let mut made = vec![];
    if std::fs::create_dir_all(root).is_err() { return made; }
    let (klabel, _, rule) = KINDS[kind.min(KINDS.len() - 1)];
    let desc = if desc.trim().is_empty() { "(describe the project here)".to_string() } else { desc.trim().to_string() };
    let claude = format!(
        "# {name}\n{desc}\n\nType: {klabel}. {rule}\n\n## Never without the user's word\n(fill in: actions that need a yes first: deploys, pushes, deleting data)\n\n## Commands\n(fill in: how to build, run and test)\n\n## Done check\n(fill in: what to run and look at before calling a task done)\n\n## Where to look\n(fill in: main folders and files, where state and docs live)\n\n## Decisions (dated; the user's choices)\n(fill in: yyyy-mm-dd: what the user chose and why)\n\n## Gotchas\n(fill in as they come up)\n"
    );
    put(root, "CLAUDE.md", &claude, &mut made);
    // On the board the description is one plain line: a line of it starting with # would read as a stage or step heading.
    let board_desc = desc.lines().map(|l| l.trim().trim_start_matches('#').trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    let board_name = name.lines().next().unwrap_or("").trim();
    put(root, "BOARD.md", &format!("# Board: {board_name}\n{board_desc}\n\n# Stage 1: Get started\n## [ ] 1. Fill in CLAUDE.md\nRead the project folder, then fill in the Commands, Done check, Where to look and Gotchas sections of CLAUDE.md. Done when a fresh session could start work from CLAUDE.md alone.\nArea: General\n"), &mut made);
    put(root, ".claude/rules/README.md", "# Rules\nOne small `.md` per area (e.g. `ui.md`, `data.md`) with the rules that only matter there. Keep each to a few lines.\n", &mut made);
    put(root, ".claude/skills/codebase-map/SKILL.md", &format!("---\nname: codebase-map\ndescription: Architecture, key files and naming conventions of {name}. Use before exploring the code.\n---\n\n# Codebase map\n(fill in: how data flows, which file does what, naming)\n"), &mut made);
    if !model.is_empty() { put(root, ".claude/settings.json", &format!("{{\n  \"model\": {}\n}}\n", serde_json::Value::from(model)), &mut made); }
    made
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_files_once_and_keeps_existing() {
        let d = std::env::temp_dir().join(format!("catz-scaffold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.to_string_lossy().to_string();
        let a = super::generate(&p, "Demo", 1, "a game", "sonnet");
        assert_eq!(a.len(), 5);
        assert!(std::fs::read_to_string(d.join(".claude/settings.json")).unwrap().contains("sonnet"));
        std::fs::write(d.join("CLAUDE.md"), "mine").unwrap();
        assert!(super::generate(&p, "Demo", 1, "", "").is_empty());
        assert_eq!(std::fs::read_to_string(d.join("CLAUDE.md")).unwrap(), "mine");
        // The template has the bare-bones sections and no old "Working rules" block.
        let d3 = d.join("three");
        super::generate(&d3.to_string_lossy(), "Demo", 0, "x", "");
        let c = std::fs::read_to_string(d3.join("CLAUDE.md")).unwrap();
        assert!(c.starts_with("# Demo\nx\n\nType: Software / app.") && !c.contains("Working rules") && !c.contains("drive-by"), "{c}");
        let heads: Vec<&str> = c.lines().filter(|l| l.starts_with("## ")).collect();
        assert_eq!(heads, ["## Never without the user's word", "## Commands", "## Done check", "## Where to look", "## Decisions (dated; the user's choices)", "## Gotchas"]);
        // A description with heading-like lines still makes a valid board whose step has an area.
        let d2 = d.join("two");
        super::generate(&d2.to_string_lossy(), "Demo", 0, "line one\n# Stage One\n## [ ] 9. x", "");
        let b = crate::board::parse(&std::fs::read_to_string(d2.join("BOARD.md")).unwrap());
        assert!(b.errors.is_empty() && b.no_area.is_empty(), "{:?}", b.errors);
        let _ = std::fs::remove_dir_all(&d);
    }
}
