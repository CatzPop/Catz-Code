//! Changes view (git diff of a chat's work): which files a chat touched, which of them lie outside its board step's `Files:` line, and their `git diff`.
//! Pure parsing except `diff`, which runs git (backend threads only, never the UI thread).
use serde_json::Value;
use std::process::Command;

/// Paths a chat touched, from transcript / stream-json lines (the same lines `console.rs` reads): `file_path` / `notebook_path` of
/// Edit, Write, MultiEdit, NotebookEdit, plus a guess from Bash / PowerShell commands (`rm`, `mv`, `cp`, `sed -i`, `git mv|rm`, `Remove-Item`...).
/// Paths inside `project` come out relative, lower case, with `/`; others stay absolute (same form). In first-seen order, no duplicates.
#[cfg(test)] // the one-shot form of `add_touched`
pub fn touched(lines: &[Value], project: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in lines { add_touched(&mut out, e, project); }
    out
}

/// [`touched`] one line at a time (a transcript that grows): adds the paths line `e` touched to `out`. True when one was new.
pub fn add_touched(out: &mut Vec<String>, e: &Value, project: &str) -> bool {
    if e["type"].as_str() != Some("assistant") { return false; }
    let n = out.len();
    let mut add = |p: &str| { let p = norm(p, project); if !p.is_empty() && !out.contains(&p) { out.push(p); } };
    for c in e["message"]["content"].as_array().into_iter().flatten() {
        if c["type"].as_str() != Some("tool_use") { continue; }
        let inp = &c["input"];
        match c["name"].as_str().unwrap_or("") {
            "Edit" | "Write" | "MultiEdit" => if let Some(p) = inp["file_path"].as_str() { add(p); },
            "NotebookEdit" => if let Some(p) = inp["notebook_path"].as_str() { add(p); },
            "Bash" | "PowerShell" => for p in command_paths(inp["command"].as_str().unwrap_or("")) { add(&p); },
            _ => {}
        }
    }
    out.len() > n
}

/// [`add_touched`] over a JSONL text (whole lines); lines without a tool call are skipped before parsing. True when a path was new.
pub fn add_touched_jsonl(out: &mut Vec<String>, text: &str, project: &str) -> bool {
    let mut changed = false;
    for l in text.lines().filter(|l| l.contains("\"tool_use\"")) { if let Ok(v) = serde_json::from_str::<Value>(l) { changed |= add_touched(out, &v, project); } }
    changed
}

fn norm(p: &str, project: &str) -> String {
    let p = p.trim().trim_matches(['"', '\'']).replace('\\', "/").to_ascii_lowercase();
    let root = project.replace('\\', "/").to_ascii_lowercase();
    let root = root.trim_end_matches('/');
    let mut p = match p.strip_prefix(root) { Some(r) if !root.is_empty() && r.starts_with('/') => r[1..].to_string(), _ => p };
    while let Some(x) = p.strip_prefix("./") { p = x.to_string(); }
    p.trim_end_matches('/').to_string()
}

/// Guess at the files a shell command changes. Only the obvious forms; anything else is ignored.
fn command_paths(cmd: &str) -> Vec<String> {
    let mut out = vec![];
    let flat = cmd.replace("&&", ";").replace("||", ";").replace(['\n', '|'], ";");
    for seg in flat.split(';') {
        let toks: Vec<&str> = seg.split_whitespace().collect();
        let Some(&first) = toks.first() else { continue };
        let first = first.to_ascii_lowercase();
        let (kind, rest): (&str, &[&str]) = match first.as_str() {
            "rm" | "mv" | "cp" | "touch" | "remove-item" | "move-item" | "copy-item" | "del" | "ri" | "mi" | "ci" => (first.as_str(), &toks[1..]),
            "git" if matches!(toks.get(1), Some(&"mv") | Some(&"rm")) => (toks[1], &toks[2..]),
            "sed" if toks.iter().any(|t| t.starts_with("-i") || *t == "--in-place" || t.starts_with("--in-place=")) => ("sed", &toks[1..]),
            _ => continue,
        };
        let mut args: Vec<&str> = vec![];
        let mut has_e = false;
        for t in rest {
            if t.starts_with('-') && t.len() > 1 { if kind == "sed" && (*t == "-e" || *t == "-f") { has_e = true; } continue; }
            if t.starts_with('$') || t.contains(['>', '<', '`']) { continue; }
            args.push(t);
        }
        if kind == "sed" && !has_e && !args.is_empty() { args.remove(0); } // the script
        if kind == "cp" || kind == "copy-item" || kind == "ci" { if let Some(l) = args.last() { out.push(l.to_string()); } continue; } // a copy changes only its target
        out.extend(args.into_iter().map(|a| a.to_string()));
    }
    out.retain(|p| !p.is_empty() && !p.starts_with(['-', '/']) || p.len() > 1 && p.as_bytes().get(1) == Some(&b':') || p.starts_with('/') && p.len() > 1 && p.contains('.'));
    out
}

/// The touched paths that a step's `Files:` line does not cover. `files_line` is the line (`Files: src/a.rs, ui/`) or just its list.
/// A missing / unreadable list can't be judged: nothing is out of scope. `Files: none`: everything is.
pub fn out_of_scope(touched: &[String], files_line: &str) -> Vec<String> {
    let l = files_line.trim();
    let parsed = crate::board::files_line(l).or_else(|| crate::board::files_line(&format!("Files: {l}")));
    let Some(Some(allowed)) = parsed else { return vec![] };
    touched.iter().filter(|t| {
        let t = t.to_ascii_lowercase().replace('\\', "/");
        !allowed.iter().any(|a| crate::board::paths_overlap(a, &t))
    }).cloned().collect()
}

/// One block of the Git pane's file list: the files of one chat (`chat` = its index in the list given to `group_files`), or `None` = not from a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group { pub chat: Option<usize>, /** indexes into the `files` given to `group_files` */ pub files: Vec<usize> }

/// Sort a repo's changed files (`git::Status.files`: repo-root-relative, lower case, an untracked folder as `dir/`) by the chat that touched them.
/// `prefix` = the project's folder inside the repo (`git::Status.prefix`); `chats` = each chat's touched paths (`touched`: project-relative).
/// A file two chats touched goes to the first of them in `chats` order, so every file is in exactly one group. Chats without a changed file
/// get no group; the files nobody touched come last under `chat: None`.
pub fn group_files(files: &[String], prefix: &str, chats: &[&[String]]) -> Vec<Group> {
    let mut owner: Vec<Option<usize>> = vec![None; files.len()];
    for (ci, touched) in chats.iter().enumerate() {
        for t in touched.iter().filter(|t| !t.starts_with('/') && !t.contains(':')) {
            let full = format!("{prefix}{}", t.to_ascii_lowercase());
            for (fi, f) in files.iter().enumerate() {
                if owner[fi].is_some() { continue; }
                // the same file; a touched folder holds the file; or an untracked folder entry holds the touched file
                if *f == full || f.strip_prefix(full.as_str()).is_some_and(|r| r.starts_with('/')) || (f.ends_with('/') && full.starts_with(f.as_str())) { owner[fi] = Some(ci); }
            }
        }
    }
    let mut out: Vec<Group> = vec![];
    for ci in 0..chats.len() {
        let fs: Vec<usize> = (0..files.len()).filter(|i| owner[*i] == Some(ci)).collect();
        if !fs.is_empty() { out.push(Group { chat: Some(ci), files: fs }); }
    }
    let rest: Vec<usize> = (0..files.len()).filter(|i| owner[*i].is_none()).collect();
    if !rest.is_empty() { out.push(Group { chat: None, files: rest }); }
    out
}

/// `git diff` text for `paths` in `root` against the commit `base` (`HEAD` = what isn't committed yet), plus a line per untracked file among them.
/// Empty paths = empty text. Runs git and waits: call from a backend thread. A git failure comes back as text, not a panic.
pub fn diff(root: &str, base: &str, paths: &[String]) -> String {
    if paths.is_empty() { return String::new(); }
    // The paths are lower case (`touched`), and git matches a path by exact case unless told otherwise.
    let specs: Vec<String> = paths.iter().map(|p| format!(":(icase,literal){p}")).collect();
    let run = |args: &[&str]| -> String {
        let mut c = Command::new("git");
        c.current_dir(root).args(args).arg("--").args(&specs);
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
        match c.output() {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
            Ok(o) => format!("git failed: {}", String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) => format!("git failed: {e}"),
        }
    };
    let mut text = run(&["diff", "--no-color", base]);
    for f in run(&["ls-files", "--others", "--exclude-standard"]).lines().filter(|l| !l.is_empty()) { text.push_str(&format!("new file (untracked): {f}\n")); }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn tu(name: &str, input: Value) -> Value { json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"x","name":name,"input":input}]}}) }

    #[test]
    fn collects_edit_tools_relative() {
        let l = vec![tu("Edit", json!({"file_path":"D:\\Proj\\src\\A.rs"})), tu("Write", json!({"file_path":"d:/proj/b.md"})), tu("Edit", json!({"file_path":"D:/Proj/src/a.rs"})),
            tu("NotebookEdit", json!({"notebook_path":"/tmp/n.ipynb"})), tu("Read", json!({"file_path":"D:/Proj/no.rs"}))];
        assert_eq!(touched(&l, "D:/Proj"), vec!["src/a.rs", "b.md", "/tmp/n.ipynb"]);
    }

    #[test]
    fn guesses_bash() {
        assert_eq!(command_paths("rm -rf a/b.txt && mv x.rs y.rs"), vec!["a/b.txt", "x.rs", "y.rs"]);
        assert_eq!(command_paths("sed -i 's/a/b/' src/q.rs"), vec!["src/q.rs"]);
        assert_eq!(command_paths("cp a.txt b.txt; ls src"), vec!["b.txt"]);
        assert_eq!(command_paths("git rm old.rs"), vec!["old.rs"]);
        assert!(command_paths("cargo build | tail -3").is_empty());
        assert_eq!(command_paths("echo hi > out.txt"), Vec::<String>::new());
    }

    #[test]
    fn scope() {
        let t: Vec<String> = ["src/changes.rs", "src/board.rs", "docs/x.md"].iter().map(|s| s.to_string()).collect();
        assert_eq!(out_of_scope(&t, "Files: src/changes.rs, docs/"), vec!["src/board.rs"]);
        assert_eq!(out_of_scope(&t, "src/*.rs"), vec!["docs/x.md"]);
        assert_eq!(out_of_scope(&t, "Files: none").len(), 3);
        assert!(out_of_scope(&t, "Files: `ui.rs` if needed").is_empty());
        assert!(out_of_scope(&t, "").is_empty());
    }

    #[test]
    fn groups_files_by_the_chat_that_touched_them() {
        let files: Vec<String> = ["app/src/a.rs", "app/src/b.rs", "app/docs/", "app/c.md", "cargo.lock", "other/x.rs"].iter().map(|s| s.to_string()).collect();
        let s = |v: &[&str]| -> Vec<String> { v.iter().map(|x| x.to_string()).collect() };
        let (one, two, three) = (s(&["src/a.rs", "docs/readme.md", "/tmp/out.txt"]), s(&["src/a.rs", "src/b.rs"]), s(&["nothing.rs"]));
        let g = group_files(&files, "app/", &[&one, &two, &three]);
        assert_eq!(g, vec![
            Group { chat: Some(0), files: vec![0, 2] },  // a.rs, and the untracked docs/ folder that holds docs/readme.md
            Group { chat: Some(1), files: vec![1] },     // b.rs; a.rs went to the first chat
            Group { chat: None, files: vec![3, 4, 5] },
        ]);
        // each file is in exactly one group
        let mut all: Vec<usize> = g.iter().flat_map(|x| x.files.clone()).collect(); all.sort();
        assert_eq!(all, (0..files.len()).collect::<Vec<_>>());
        // a touched folder owns the files below it; no chats = one "not from a chat" group; no files = no groups
        let dir = s(&["src"]);
        assert_eq!(group_files(&files, "app/", &[&dir])[0], Group { chat: Some(0), files: vec![0, 1] });
        assert_eq!(group_files(&files, "app/", &[]), vec![Group { chat: None, files: (0..6).collect() }]);
        assert!(group_files(&[], "", &[&one]).is_empty());
    }

    #[test]
    fn diff_empty_and_bad_dir() {
        assert_eq!(diff(".", "HEAD", &[]), "");
        assert!(diff("D:/definitely/not/here", "HEAD", &["a".into()]).starts_with("git failed"));
    }
}
