//! Changes view (git diff of a chat's work): which files a chat touched, which of them lie outside its board step's `Files:` line, and their `git diff`.
//! Pure parsing except `diff`, which runs git (backend threads only, never the UI thread).
use serde_json::Value;
use std::process::Command;

/// Paths a chat touched, from transcript / stream-json lines (the same lines `console.rs` reads): `file_path` / `notebook_path` of
/// Edit, Write, MultiEdit, NotebookEdit, plus a guess from Bash / PowerShell commands (`rm`, `mv`, `cp`, `sed -i`, `git mv|rm`, `Remove-Item`...), seen from the folder the command ran in.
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
            // The line's `cwd` is the folder the command starts in.
            t @ ("Bash" | "PowerShell") => for p in command_paths(inp["command"].as_str().unwrap_or(""), e["cwd"].as_str().filter(|c| !c.is_empty()).unwrap_or(project), t == "PowerShell") { add(&p); },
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

/// One word of a shell command, quotes taken off. `None` = its text can't be known (`$x`, `$(...)`, backticks, `~`).
type Word = Option<String>;
enum Tok { Cmd(Vec<Word>), /** `(` and `)`: a Bash subshell, its `cd` ends with it */ Open, Close }

/// Split a Bash / PowerShell (`ps`) command text into its simple commands. Redirects, comments, heredoc bodies and here-strings are left out.
/// `nested` = inside a `$(`: ends after the `)` that closes it.
#[allow(unused_assignments)] // the macros reset the word's state also where nothing reads it again
fn lex(c: &[char], i: &mut usize, ps: bool, nested: bool) -> Vec<Tok> {
    let mut out = vec![];
    let mut words: Vec<Word> = vec![];
    let (mut w, mut open, mut known) = (String::new(), false, true); // the word being read
    let mut redirect = false; // the next word is a redirect's target
    let mut heredocs: Vec<String> = vec![];
    let mut depth = 0;
    macro_rules! word { () => {{ if open { let t = std::mem::take(&mut w); if !std::mem::take(&mut redirect) { words.push(known.then_some(t)); } open = false; known = true; } }} }
    macro_rules! end { () => {{ word!(); redirect = false; if !words.is_empty() { out.push(Tok::Cmd(std::mem::take(&mut words))); } }} }
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while *i < c.len() {
        let ch = c[*i];
        *i += 1;
        match ch {
            '\'' if ps && w == "@" => { // @' ... '@
                while *i < c.len() && !(c[*i - 1] == '\n' && c[*i] == '\'' && at(*i + 1) == '@') { *i += 1; }
                *i = (*i + 2).min(c.len()); known = false;
            }
            '"' if ps && w == "@" => {
                while *i < c.len() && !(c[*i - 1] == '\n' && c[*i] == '"' && at(*i + 1) == '@') { *i += 1; }
                *i = (*i + 2).min(c.len()); known = false;
            }
            '\'' => { open = true; while *i < c.len() && c[*i] != '\'' { w.push(c[*i]); *i += 1; } *i += 1; }
            '"' => {
                open = true;
                while *i < c.len() && c[*i] != '"' {
                    let q = c[*i];
                    *i += 1;
                    match q {
                        '$' => { known = false; if at(*i) == '(' { *i += 1; lex(c, i, ps, true); } }
                        '`' if !ps => { known = false; while *i < c.len() && c[*i] != '`' { *i += 1; } *i += 1; }
                        '\\' if !ps && matches!(at(*i), '"' | '\\' | '$' | '`') => { w.push(c[*i]); *i += 1; }
                        '`' if *i < c.len() => { w.push(c[*i]); *i += 1; }
                        _ => w.push(q),
                    }
                }
                *i += 1;
            }
            '$' => {
                open = true; known = false;
                if at(*i) == '(' { *i += 1; lex(c, i, ps, true); }
                else if at(*i) == '{' { while *i < c.len() && c[*i] != '}' { *i += 1; } *i += 1; }
            }
            '`' if !ps => { open = true; known = false; while *i < c.len() && c[*i] != '`' { *i += 1; } *i += 1; }
            '\\' | '`' if (ch == '`') == ps && matches!(at(*i), '\n' | '\r') => { if at(*i) == '\r' { *i += 1; } if at(*i) == '\n' { *i += 1; } } // the line goes on
            // An escape; before a letter it is a Windows path's own `\`.
            '\\' if !ps && *i < c.len() && !c[*i].is_alphanumeric() && !matches!(c[*i], '.' | '_' | '-') => { open = true; w.push(c[*i]); *i += 1; }
            '`' if *i < c.len() => { open = true; w.push(c[*i]); *i += 1; }
            '#' if !open => while *i < c.len() && c[*i] != '\n' { *i += 1; },
            '\n' => {
                end!();
                for d in heredocs.drain(..) {
                    // No end line (`1 << 2`): it was no heredoc.
                    let mut j = *i;
                    while j < c.len() {
                        let e = c[j..].iter().position(|x| *x == '\n').map_or(c.len(), |n| j + n);
                        let hit = c[j..e].iter().collect::<String>().trim() == d;
                        j = (e + 1).min(c.len());
                        if hit { *i = j; break; }
                    }
                }
            }
            '<' if !ps && at(*i) == '<' && at(*i + 1) != '<' => {
                word!();
                *i += 1;
                if at(*i) == '-' { *i += 1; }
                while matches!(at(*i), ' ' | '\t') { *i += 1; }
                let mut d = String::new();
                while *i < c.len() && !c[*i].is_whitespace() && !matches!(c[*i], ';' | '&' | '|' | ')' | '<' | '>') { if !matches!(c[*i], '\'' | '"' | '\\') { d.push(c[*i]); } *i += 1; }
                if !d.is_empty() { heredocs.push(d); }
            }
            '>' | '<' => {
                if w.chars().all(|x| x.is_ascii_digit() || x == '*') { w.clear(); open = false; } // `2>`: a stream, not a word
                word!();
                while matches!(at(*i), '>' | '<' | '&' | '|') { *i += 1; }
                redirect = true;
            }
            '&' if at(*i) == '>' => word!(),
            ';' | '|' | '&' => end!(),
            '{' | '}' if ps => end!(),
            '(' => { end!(); depth += 1; out.push(Tok::Open); }
            ')' => { end!(); if depth == 0 && nested { return out; } depth -= 1; out.push(Tok::Close); }
            ',' if ps => word!(),
            _ if ch.is_whitespace() => word!(),
            _ => { if ch == '~' && !open { known = false; } open = true; w.push(ch); }
        }
    }
    end!();
    out
}

/// `p` as a full path with `/`, seen from the folder `cwd` (`None` = not known): `/f/x` (Git Bash) is `f:/x`, `.` and `..` are worked out.
fn resolve(cwd: Option<&str>, p: &str) -> Option<String> {
    let p = p.replace('\\', "/");
    let b = p.as_bytes();
    let drive = |b: &[u8]| b.len() > 1 && b[0].is_ascii_alphabetic() && b[1] == b':';
    let full = if drive(b) { p }
        else if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b'/' { format!("{}:{}", b[1] as char, &p[2..]) }
        else if p.starts_with('/') { p }
        else { format!("{}/{p}", cwd?.replace('\\', "/")) };
    let mut parts: Vec<&str> = vec![];
    for s in full.split('/').skip(full.starts_with('/') as usize) {
        match s { "" | "." => {} ".." => if parts.len() > 1 || full.starts_with('/') { parts.pop(); }, _ => parts.push(s) }
    }
    Some(format!("{}{}", if full.starts_with('/') { "/" } else { "" }, parts.join("/")))
}

/// Guess at the files a shell command changes, as full paths; `cwd` = the folder it starts in, `cd` in it is followed. Only the obvious
/// forms; anything else is ignored, and so is a path that can't be known (`$x/a`, a relative one after `cd $x`).
fn command_paths(cmd: &str, cwd: &str, ps: bool) -> Vec<String> {
    let mut out = vec![];
    let mut cwd: Option<String> = Some(cwd.to_string());
    let (mut subshells, mut pushed) = (vec![], vec![]);
    let chars: Vec<char> = cmd.chars().collect();
    for tok in lex(&chars, &mut 0, ps, false) {
        let words = match tok {
            Tok::Cmd(w) => w,
            Tok::Open => { subshells.push(cwd.clone()); continue; }
            Tok::Close => { if let Some(c) = subshells.pop() { if !ps { cwd = c; } } continue; }
        };
        // `do cp a b`, `X=1 cp a b`: the command is the word after.
        let env = |w: &str| w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let skip = words.iter().take_while(|w| w.as_deref().is_some_and(|w| matches!(w, "do" | "then" | "else" | "if" | "while" | "{" | "!") || env(w))).count();
        let words = &words[skip..];
        let Some(Some(first)) = words.first() else { continue };
        let (mut kind, mut rest) = (first.to_ascii_lowercase(), &words[1..]);
        let mut dir = cwd.clone(); // where this one command runs
        if kind == "git" {
            while let Some(f) = rest.first().and_then(|w| w.as_deref()).filter(|f| f.starts_with('-')) {
                let val = matches!(f, "-C" | "-c");
                if f == "-C" { dir = rest.get(1).and_then(|w| w.as_deref()).and_then(|p| resolve(dir.as_deref(), p)); }
                rest = rest.get(1 + val as usize..).unwrap_or(&[]);
            }
            kind = match rest.first() { Some(Some(s)) if s == "mv" || s == "rm" => s.clone(), _ => continue };
            rest = &rest[1..];
        }
        let kind = match kind.as_str() {
            "cd" | "chdir" | "sl" | "set-location" => "cd",
            "pushd" | "push-location" => "pushd",
            "popd" | "pop-location" => { cwd = pushed.pop().flatten(); continue; }
            "cp" | "copy-item" | "ci" => "cp",
            "mv" | "move-item" | "mi" => "mv",
            "rm" | "remove-item" | "del" | "ri" => "rm",
            "touch" => "touch",
            "sed" => "sed",
            _ => continue,
        };
        // A bundle of sed's one-letter options, as in `-Ei`, `-ne`; after an `i` comes the backup's suffix.
        let bundle = |f: &str, l: char| f.strip_prefix('-').is_some_and(|f| f.trim_start_matches(['n', 'E', 'r', 's', 'u', 'z']).starts_with(l));
        if kind == "sed" && !rest.iter().flatten().any(|t| bundle(t, 'i') || t == "--in-place" || t.starts_with("--in-place=")) { continue; }
        let mut args: Vec<&Word> = vec![];
        let mut target: Option<&Word> = None; // given by name
        let mut script = false;
        let mut it = rest.iter();
        while let Some(t) = it.next() {
            let Some(f) = t.as_deref().filter(|f| f.starts_with('-') && f.len() > 1) else { args.push(t); continue };
            let l = f.to_ascii_lowercase();
            match (kind, l.as_str()) {
                ("sed", _) if bundle(f, 'e') || bundle(f, 'f') || matches!(f, "--expression" | "--file") => { script = true; it.next(); }
                ("sed", _) if f.starts_with("--expression=") || f.starts_with("--file=") => script = true,
                ("cp" | "mv", "-destination") => target = it.next(),
                ("cp" | "mv", _) if !ps && matches!(f, "-t" | "--target-directory") => target = it.next(),
                ("touch", _) if matches!(f, "-d" | "-r" | "-t") => { it.next(); }
                (_, "-erroraction" | "-ea" | "-filter" | "-include" | "-exclude") => { it.next(); }
                _ => {}
            }
        }
        match kind {
            "cd" | "pushd" => {
                if kind == "pushd" { pushed.push(cwd.clone()); }
                cwd = match args.last() { Some(Some(p)) => resolve(cwd.as_deref(), p), _ => None }; // `cd`, `cd -`, `cd $x`
                continue;
            }
            "sed" if !script && !args.is_empty() => { args.remove(0); }
            _ => {}
        }
        let mut names: Vec<String> = vec![];
        if kind == "cp" || kind == "mv" {
            let target = target.or_else(|| args.pop());
            if kind == "mv" { names.extend(args.iter().filter_map(|a| (*a).clone())); } // a copy changes only its target
            if let Some(Some(t)) = target {
                // Into a folder: the files in it, when they are known; never all of a folder that is only `.`.
                let dots = matches!(t.rsplit(['/', '\\']).next(), Some("." | ".."));
                let into: Option<Vec<String>> = args.iter().map(|a| a.as_deref().filter(|a| !a.contains(['*', '?'])).and_then(|a| a.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()).filter(|n| !matches!(*n, "" | "." | "..")).map(|n| format!("{t}/{n}"))).collect();
                match into { Some(v) if (dots || t.ends_with(['/', '\\'])) && !v.is_empty() => names.extend(v), _ if dots => {} _ => names.push(t.clone()) }
            }
        } else { names.extend(args.iter().filter_map(|a| (*a).clone())); }
        for n in names {
            if n.is_empty() || n.contains(['\n', '<', '>']) { continue; }
            let Some(p) = resolve(dir.as_deref(), &n) else { continue };
            // `/q` is a flag, `/dev/null` no file; a `:` that isn't the drive's is `Env:X`.
            if p.starts_with('/') && !p.contains('.') || p.char_indices().any(|(i, c)| c == ':' && i != 1) { continue; }
            out.push(p);
        }
    }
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

/// How long each git command of `diff` may take (seconds).
const DIFF_SECS: u64 = 20;

/// `git diff` text for `paths` in `root` against the commit `base` (`HEAD` = what isn't committed yet), plus a line per untracked file among them.
/// Empty paths = empty text. Runs git and waits (each of the two commands up to `DIFF_SECS`): call from a backend thread. A git failure
/// comes back as text, not a panic.
pub fn diff(root: &str, base: &str, paths: &[String]) -> String {
    if paths.is_empty() { return String::new(); }
    // The paths are lower case (`touched`), and git matches a path by exact case unless told otherwise.
    let specs: Vec<String> = paths.iter().map(|p| format!(":(icase,literal){p}")).collect();
    let run = |args: &[&str]| -> Result<String, String> {
        let mut c = Command::new("git");
        c.current_dir(root).env("GIT_OPTIONAL_LOCKS", "0").args(args).arg("--").args(&specs);
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
        match crate::util::run_timeout(c, None, DIFF_SECS) {
            Some((true, out, _)) => Ok(String::from_utf8_lossy(&out).into_owned()),
            Some((false, _, err)) => Err(format!("git failed: {}", String::from_utf8_lossy(&err).trim())),
            None => Err("git failed: it couldn't be started".into()),
        }
    };
    let mut text = match run(&["diff", "--no-color", base]) { Ok(t) => t, Err(e) => return e };
    match run(&["ls-files", "--others", "--exclude-standard"]) {
        Ok(l) => for f in l.lines().filter(|l| !l.is_empty()) { text.push_str(&format!("new file (untracked): {f}\n")); },
        Err(e) => text.push_str(&format!("{e}\n")),
    }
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

    /// What one command touches, run in `cwd` (the transcript line's) by a chat of the project `F:\Project Beyond`.
    fn sh(tool: &str, cwd: &str, cmd: &str) -> Vec<String> {
        let mut l = tu(tool, json!({"command":cmd}));
        if !cwd.is_empty() { l["cwd"] = json!(cwd); }
        touched(&[l], "F:\\Project Beyond")
    }
    const ROOT: &str = "F:\\Project Beyond";

    #[test]
    fn guesses_bash() {
        let t = |c: &str| sh("Bash", "", c);
        assert_eq!(t("rm -rf a/b.txt && mv x.rs y.rs"), ["a/b.txt", "x.rs", "y.rs"]);
        assert_eq!(t("sed -i 's/a/b/' src/q.rs"), ["src/q.rs"]);
        assert_eq!(t("cp a.txt b.txt; ls src"), ["b.txt"]);
        assert_eq!(t("git rm old.rs"), ["old.rs"]);
        assert!(t("cargo build | tail -3").is_empty());
        assert!(t("echo hi > out.txt").is_empty());
    }

    #[test]
    fn shell_paths_start_at_the_commands_folder() {
        // f156aae0: a scratch copy is not the repo's client/scene/default.level
        assert_eq!(sh("Bash", "F:\\Project Beyond\\local\\scratch\\s3-2\\client", "cd \"F:/Project Beyond/local/scratch/s3-2\"; cp cabin.level client/scene/default.level"), ["local/scratch/s3-2/client/scene/default.level"]);
        // no `cd`: the line's own folder
        assert_eq!(sh("Bash", "F:\\Project Beyond\\client", "rm classes/a.rs ../docs/b.md"), ["client/classes/a.rs", "docs/b.md"]);
        // fe8d00de: a worktree, by its Git Bash path
        assert_eq!(sh("Bash", ROOT, "cd \"/f/Project Beyond/local/worktrees/s397\" && cp /tmp/fl.toml client/flight/Cargo.toml"), ["local/worktrees/s397/client/flight/cargo.toml"]);
        // the chat's root is the worktree and it steps out to the main tree: another file
        let mut l = tu("Bash", json!({"command":"rm a.rs; cd '/f/Project Beyond' && rm a.rs"}));
        l["cwd"] = json!("F:\\Project Beyond--worktrees\\b1");
        assert_eq!(touched(&[l], "F:\\Project Beyond--worktrees\\b1"), ["a.rs", "f:/project beyond/a.rs"]);
        assert_eq!(sh("Bash", ROOT, "(cd client && rm a.rs); rm b.rs"), ["client/a.rs", "b.rs"], "a subshell's cd ends with it");
        assert_eq!(sh("Bash", ROOT, "pushd client; rm a.rs; popd; rm b.rs; git -C game rm c.rs"), ["client/a.rs", "b.rs", "game/c.rs"]);
        assert_eq!(sh("Bash", ROOT, "cd $W && rm a.rs \"F:/Project Beyond/b.rs\""), ["b.rs"], "an unknown folder: only full paths count");
        assert_eq!(sh("Bash", ROOT, "for d in a b; do cd $d; rm x.rs; done"), Vec::<String>::new());
    }

    #[test]
    fn an_unknown_target_names_nothing() {
        // d5b8f5dc
        assert_eq!(sh("Bash", ROOT, "S=local/scratch/s3-14; cp client/scene/default.level $S/scene/; cp -r client/classes $S/classes 2>/dev/null"), Vec::<String>::new());
        assert_eq!(sh("Bash", ROOT, "cp $P/client.exe local/client.exe.before 2>/dev/null"), ["local/client.exe.before"]);
        assert_eq!(sh("Bash", ROOT, "cp a.txt \"$(dirname \"$f\")/b c.txt\"; mv x.rs `pwd`/y.rs"), ["x.rs"]);
        assert_eq!(sh("Bash", ROOT, "cp docs/a.txt client/; cd client; cp ../b.txt ."), ["client/a.txt", "client/b.txt"], "a copy into a folder changes one file of it");
    }

    #[test]
    fn quoted_scripts_and_heredocs_are_not_files() {
        // 22e6584f
        assert_eq!(sh("Bash", ROOT, "f=local/NOTES.md; sed -i 's/the scratch client has none, so/the project has one (pak | rm x.rs)/; s/    halve exactly/ halve/' $f; sed -n 1p $f"), Vec::<String>::new());
        assert_eq!(sh("Bash", ROOT, "sed -i 's/a client/b; rm c/' docs/x.md"), ["docs/x.md"]);
        assert_eq!(sh("Bash", ROOT, "sed -Ei -e 's/a b/c/' -e \"s/$x y/z/\" docs/x.md"), ["docs/x.md"]);
        assert_eq!(sh("Bash", ROOT, "python - <<'EOF'\n# don't\nrm no.rs\nEOF\nrm yes.rs"), ["yes.rs"]);
        assert_eq!(sh("Bash", ROOT, "git commit -m \"$(cat <<'EOF'\nit's (one\nrm no.rs\nEOF\n)\" && rm yes.rs # don't rm no.rs"), ["yes.rs"]);
    }

    #[test]
    fn git_bash_paths_and_spaces() {
        assert_eq!(sh("Bash", ROOT, "rm '/f/Project Beyond/docs/My Notes.md' \"docs/b c.md\" docs/d\\ e.md"), ["docs/my notes.md", "docs/b c.md", "docs/d e.md"]);
        assert_eq!(sh("Bash", ROOT, "rm -f /tmp/x.txt /d/other/y.txt"), ["/tmp/x.txt", "d:/other/y.txt"]);
    }

    #[test]
    fn powershell_forms() {
        assert_eq!(sh("PowerShell", ROOT, "Set-Location 'F:\\Project Beyond\\client'; Copy-Item \"C:\\a b\\x.exe\" target\\x.exe -Force -ErrorAction SilentlyContinue"), ["client/target/x.exe"]);
        assert_eq!(sh("PowerShell", ROOT, "Copy-Item -Destination docs\\b.md -Path a.md; Copy-Item docs\\a.md $tmp -Force; if (Test-Path a) { Remove-Item a.rs,b.rs }"), ["docs/b.md", "a.rs", "b.rs"]);
        assert_eq!(sh("PowerShell", ROOT, "Remove-Item Env:FOO -ErrorAction SilentlyContinue; $x = @'\nit's\nrm no.rs\n'@\nrm yes.rs"), ["yes.rs"]);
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
