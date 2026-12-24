//! Changes view (git diff of a chat's work): which files a chat touched, which of them lie outside its board step's `Files:` line, and their `git diff`.
//! Pure parsing except `diff`, which runs git (backend threads only, never the UI thread).
use serde_json::Value;
use std::collections::{HashMap, HashSet};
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
fn command_paths(cmd: &str, cwd: &str, ps: bool) -> Vec<String> { command_walk(cmd, cwd, ps).0 }

/// [`command_paths`], and every folder the command works in as far as it is known (`cwd`, then each `cd` and `git -C`, in order).
fn command_walk(cmd: &str, cwd: &str, ps: bool) -> (Vec<String>, Vec<String>) {
    let mut out = vec![];
    let mut dirs = vec![cwd.to_string()];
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
            dirs.extend(dir.clone());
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
                dirs.extend(cwd.clone());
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
    (out, dirs)
}

/// Add the files the shell changed (`code::Edit`s of a Bash / PowerShell call) to a chat's touched paths, named as [`add_touched`] does.
pub fn add_shell_edits(out: &mut Vec<String>, edits: &[crate::code::Edit], project: &str) {
    for e in edits.iter().filter(|e| is_shell(&e.tool)) { let p = norm(&e.path, project); if !p.is_empty() && !out.contains(&p) { out.push(p); } }
}

pub fn is_shell(tool: &str) -> bool { matches!(tool, "Bash" | "PowerShell") }

/// A file one shell command changed. `patch` = its hunks as a `structuredPatch`, null when nobody logged them.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellFile { pub path: String, pub created: bool, pub patch: Value }

/// A finished shell command. `files` = what Claude Code logged for it (`bashEditDiff`) and the command names; times in ms (0 = unknown).
#[derive(Clone, Debug)]
pub struct ShellRun { pub id: String, pub tool: String, pub start: f64, pub end: f64, pub files: Vec<ShellFile>, cmd: String, cwd: String, out: String }

/// Pairs the shell calls of a transcript with their results, line by line.
#[derive(Clone, Default)]
pub struct Shells { open: HashMap<String, (String, String, String, f64)>, seen: HashSet<String> }

impl Shells {
    /// A `tool_use` block of the assistant line `e`.
    pub fn call(&mut self, e: &Value, c: &Value) {
        let (id, name) = (c["id"].as_str().unwrap_or(""), c["name"].as_str().unwrap_or(""));
        if id.is_empty() || !is_shell(name) || !self.seen.insert(id.to_string()) { return; }
        self.open.insert(id.into(), (name.into(), c["input"]["command"].as_str().unwrap_or("").into(), e["cwd"].as_str().unwrap_or("").into(), stamp(e)));
    }

    /// A `tool_result` block of the user line `e`. None = not a shell call's, or one seen before.
    /// `bashEditDiff` is a beta field ("best effort"): it lists all that changed while the command ran, other chats' files too, so only the
    /// files the command names count; its shape may change, so whatever doesn't fit is left out.
    pub fn result(&mut self, e: &Value, c: &Value) -> Option<ShellRun> {
        let id = c["tool_use_id"].as_str()?;
        let (tool, cmd, cwd, start) = self.open.remove(id)?;
        let r = if e["toolUseResult"].is_null() { &e["tool_use_result"] } else { &e["toolUseResult"] };
        let d = &r["bashEditDiff"];
        let mut files: Vec<ShellFile> = vec![];
        if d.is_object() && d["unavailable"].as_bool() != Some(true) {
            let text = plain(&cmd);
            let list = |k: &str| d[k].as_array().into_iter().flatten().filter_map(|p| p.as_str()).collect::<Vec<_>>();
            let made = list("createdFiles");
            let with_hunks = d["files"].as_array().into_iter().flatten().filter_map(|f| Some((f["filePath"].as_str()?, f["created"].as_bool() == Some(true), f["hunks"].clone())));
            // Hunks come for the first few files only; the rest are just names.
            for (p, created, patch) in with_hunks.chain(["changedFiles", "createdFiles", "deletedFiles"].into_iter().flat_map(list).map(|p| (p, false, Value::Null))) {
                if files.iter().any(|f| same(&f.path, p)) || !names(&text, p) { continue; }
                files.push(ShellFile { path: p.into(), created: created || made.contains(&p), patch });
            }
        }
        // (A failed command's result is plain text.)
        let out = ["stdout", "stderr"].iter().filter_map(|k| r[*k].as_str()).chain(r.as_str()).collect::<Vec<_>>().join("\n");
        Some(ShellRun { id: id.into(), tool, start, end: stamp(e), files, cmd, cwd, out })
    }
}

fn stamp(e: &Value) -> f64 { e["timestamp"].as_str().and_then(crate::util::parse_iso).unwrap_or(0.0) }
fn same(a: &str, b: &str) -> bool { crate::util::norm_path(a) == crate::util::norm_path(b) }

/// A command's text to look for paths in: lower case, `/` for `\` and for an escaped `\\`.
fn plain(cmd: &str) -> String { cmd.replace('\\', "/").replace("//", "/").to_lowercase() }

/// Does a command (`text` = its [`plain`] text, scripts in it included) name the file with the full path `path`? By its whole path or the end of it from
/// a folder's start (`src/a.rs`, `$D/a.rs`, `../a.rs`), but not as another folder's file of the same name (`other/a.rs`).
fn names(text: &str, path: &str) -> bool {
    let full = plain(path);
    let base = full.rsplit('/').next().unwrap_or("");
    if base.is_empty() { return false; }
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let git_bash = full.split_once(":/").map(|(d, p)| format!("/{d}/{p}")); // `/f/x` is `f:/x`
    text.match_indices(base).any(|(i, _)| {
        let end = i + base.len();
        let mut after = text[end..].chars();
        match after.next() { Some('.') => if after.next().is_some_and(char::is_alphanumeric) { return false; }, Some(c) if part(c) => return false, _ => {} }
        [Some(&full), git_bash.as_ref()].into_iter().flatten().any(|p| {
            let n: usize = p.chars().rev().zip(text[..end].chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
            if n == p.len() { return true; }
            let (left, hit) = p.split_at(p.len() - n);
            if left.ends_with('/') && !text[..end - n].ends_with(part) { return hit.contains(['.', '/']); } // (a bare `build` is a word, not a file)
            let Some(s) = hit.find('/') else { return false };
            // What stands before the last `/` they share: nothing known (`"$(x)/`, `{root}/`), a dot folder or a variable.
            let before = &text[..end - (n - s)];
            let dir = before.rsplit(|c| !part(c)).next().unwrap_or("");
            matches!(dir, "" | "." | "..") || before[..before.len() - dir.len()].ends_with(['$', '%'])
        })
    })
}

/// A commit as the reflog has it (`at` in ms, whole seconds). The committer's time: an amended commit keeps its author's, and both are in there.
#[derive(Clone, Debug)]
struct Made { sha: String, at: f64, subject: String, files: Vec<String> }

/// How long a repo's list of tracked files is good for, and the most files one commit adds to a chat.
const TRACKED_SECS: u64 = 60;
const COMMIT_FILES: usize = 100;

/// What disk and git say about shell commands, with what was read of each repo. Runs git and waits: backend threads only.
#[derive(Default)]
pub struct Repos { /** root -> file name -> the tracked paths with that name (lower case) */ tracked: HashMap<String, (std::time::Instant, HashMap<String, Vec<String>>)>, /** root -> when it was read, the commits */ made: HashMap<String, (f64, Vec<Made>)> }

fn git_out(root: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git");
    c.current_dir(root).env("GIT_OPTIONAL_LOCKS", "0").args(["-c", "core.quotePath=false"]).args(args);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    match crate::util::run_timeout(c, None, crate::git::limit(DIFF_SECS)) { Some((true, out, _)) => Some(String::from_utf8_lossy(&out).into_owned()), _ => None }
}

/// The repo or worktree a folder is in.
fn repo_root(dir: &str) -> Option<String> {
    if dir.is_empty() { return None; }
    std::path::Path::new(dir).ancestors().find(|d| d.join(".git").exists()).map(|d| {
        let d = d.to_string_lossy().replace('\\', "/");
        // (`cd /f/x` gives a small drive letter)
        if d.as_bytes().get(1) == Some(&b':') { d[..1].to_uppercase() + d[1..].trim_end_matches('/') } else { d.trim_end_matches('/').to_string() }
    })
}

impl Repos {
    /// The files `run` changed that its log line doesn't have: those of the commits it made, and the tracked files it names that were last
    /// written while it ran. (Written again since: that can't be told any more.) `known` = the changed lines (with their sign) the chat already
    /// shows for a file, None = all of them: a commit holds everything since the one before, so only its hunks that are mostly new count.
    pub fn more(&mut self, run: &ShellRun, known: impl Fn(&str) -> Option<HashSet<String>>) -> Vec<ShellFile> {
        if run.start <= 0.0 || run.end < run.start { return vec![]; }
        let mut roots: Vec<String> = vec![];
        for d in command_walk(&run.cmd, &run.cwd, run.tool == "PowerShell").1.iter().rev() { if let Some(r) = repo_root(d) { if !roots.iter().any(|x| same(x, &r)) { roots.push(r); } } }
        let mut out: Vec<ShellFile> = vec![];
        if run.cmd.contains("commit") { for r in &roots { out.extend(self.commits_of(run, r, &known)); } }
        let text = plain(&run.cmd);
        let words: HashSet<&str> = text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))).map(|w| w.trim_end_matches('.')).filter(|w| w.contains('.')).collect();
        if words.is_empty() { return out; }
        for r in &roots {
            let tracked = self.tracked(r);
            for p in words.iter().filter_map(|w| tracked.get(*w)).flatten() {
                let full = format!("{r}/{p}").replace('/', "\\");
                if out.iter().chain(&run.files).any(|f| same(&f.path, &full)) || !names(&text, &full) { continue; }
                let at = std::fs::metadata(&full).ok().filter(|m| m.is_file()).map(|m| crate::util::mtime_ms(&m));
                if at.is_some_and(|t| t >= run.start && t <= run.end) { out.push(ShellFile { path: full, created: false, patch: Value::Null }); }
            }
        }
        out
    }

    fn tracked(&mut self, root: &str) -> &HashMap<String, Vec<String>> {
        if self.tracked.get(root).is_none_or(|t| t.0.elapsed().as_secs() >= TRACKED_SECS) {
            let mut m: HashMap<String, Vec<String>> = HashMap::new();
            for p in git_out(root, &["ls-files", "-z"]).unwrap_or_default().split('\0').filter(|p| !p.is_empty()) { m.entry(p.rsplit('/').next().unwrap_or(p).to_lowercase()).or_default().push(p.to_string()); }
            self.tracked.insert(root.into(), (std::time::Instant::now(), m));
        }
        &self.tracked[root].1
    }

    /// The commits `run` made in `root`: made while it ran, with the message in the command. A message that isn't there (`-F file`, `--amend`)
    /// counts when it was the only commit made here meanwhile and the output names it.
    fn commits_of(&mut self, run: &ShellRun, root: &str, known: &impl Fn(&str) -> Option<HashSet<String>>) -> Vec<ShellFile> {
        if self.made.get(root).is_none_or(|m| m.0 <= run.end + 1000.0) {
            let at = crate::util::now_ms();
            // The reflog is this worktree's own, and still has what was amended or rebased since.
            let log = git_out(root, &["log", "-g", "-n", "1000", "--no-renames", "--no-color", "--no-show-signature", "--name-only", "--format=%x1e%h%x1f%ct%x1f%s"]).unwrap_or_default();
            let made = log.split('\x1e').filter_map(|rec| {
                let mut l = rec.lines();
                let mut h = l.next()?.splitn(3, '\x1f');
                let sha = h.next()?.to_string();
                let made_at = h.next()?.parse::<f64>().ok()? * 1000.0;
                Some(Made { sha, at: made_at, subject: h.next()?.to_string(), files: l.filter(|l| !l.is_empty()).map(String::from).collect() })
            }).collect();
            self.made.insert(root.into(), (at, made));
        }
        let mut seen = HashSet::new();
        let meanwhile: Vec<&Made> = self.made[root].1.iter().filter(|m| m.at >= (run.start / 1000.0).floor() * 1000.0 && m.at <= run.end && seen.insert(&m.sha)).collect();
        let bare = |s: &str| s.replace(['\\', '`'], "");
        let cmd = bare(&run.cmd);
        let mut mine: Vec<&Made> = meanwhile.iter().copied().filter(|m| !m.subject.is_empty() && cmd.contains(&bare(&m.subject))).collect();
        if mine.is_empty() && meanwhile.len() == 1 && run.out.contains(&meanwhile[0].sha) { mine = meanwhile; }
        let mut out: Vec<ShellFile> = vec![];
        for m in mine {
            let full = |f: &str| format!("{root}/{f}").replace('/', "\\");
            let new: Vec<(&String, HashSet<String>)> = m.files.iter().filter_map(|f| Some((f, known(&full(f))?))).take(COMMIT_FILES).collect();
            if new.is_empty() { continue; }
            let specs: Vec<String> = new.iter().map(|(f, _)| format!(":(top,literal){f}")).collect();
            let mut args = vec!["show", "--no-color", "--no-ext-diff", "--no-renames", "--no-show-signature", "--src-prefix=a/", "--dst-prefix=b/", "--format=", &m.sha, "--"];
            args.extend(specs.iter().map(String::as_str));
            let mut diffs = patches(&git_out(root, &args).unwrap_or_default());
            for (f, had) in new {
                let (created, mut patch) = diffs.remove(f).unwrap_or_default();
                // Most of its lines are new: a hunk that only touches up what is already shown would count it all twice.
                let fresh = |h: &Value| {
                    let (mut new, mut all) = (0, 0);
                    for l in h["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).filter(|l| l.starts_with(['+', '-']) && !l[1..].trim().is_empty()) { all += 1; new += !had.contains(l.trim_end_matches('\r')) as usize; }
                    new * 2 > all
                };
                // (No hunks: a binary file.)
                match patch.as_array_mut() { Some(h) => { if !had.is_empty() { h.retain(fresh); } if h.is_empty() { continue; } } None => if !had.is_empty() { continue; } }
                out.push(ShellFile { path: full(f), created, patch });
            }
        }
        out
    }
}

/// The files of a `git diff` text: path -> (is it new, its hunks as a `structuredPatch`).
fn patches(diff: &str) -> HashMap<String, (bool, Value)> {
    let mut out: HashMap<String, (bool, Value)> = HashMap::new();
    let (mut path, mut created, mut left) = (String::new(), false, (0usize, 0usize)); // `left` = lines the open hunk still has, old and new
    for l in diff.split('\n') {
        if left != (0, 0) {
            match l.as_bytes().first() { Some(b'+') => left.1 = left.1.saturating_sub(1), Some(b'-') => left.0 = left.0.saturating_sub(1), Some(b'\\') => continue, _ => left = (left.0.saturating_sub(1), left.1.saturating_sub(1)) }
            if let Some(ls) = out.get_mut(&path).and_then(|f| f.1.as_array_mut()).and_then(|h| h.last_mut()).and_then(|h| h["lines"].as_array_mut()) { ls.push(l.into()); }
        } else if l.starts_with("diff --git ") { path.clear(); created = false; }
        else if l.starts_with("new file mode") { created = true; }
        // (git ends a name that has spaces with a tab)
        else if let Some(p) = l.strip_prefix("--- a/").or_else(|| l.strip_prefix("+++ b/")) { path = p.trim_end_matches('\t').to_string(); }
        else if let Some(h) = l.strip_prefix("@@ -") {
            let mut it = h.split(' ').take(2).map(|r| { let (a, n) = r.trim_start_matches('+').split_once(',').unwrap_or((r.trim_start_matches('+'), "1")); (a.parse::<usize>().unwrap_or(0), n.parse::<usize>().unwrap_or(0)) });
            let (a, b) = (it.next().unwrap_or_default(), it.next().unwrap_or_default());
            left = (a.1, b.1);
            let f = out.entry(path.clone()).or_insert_with(|| (created, serde_json::json!([])));
            if let Some(v) = f.1.as_array_mut() { v.push(serde_json::json!({ "oldStart": a.0, "newStart": b.0, "lines": [] })); }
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

    /// A Bash call and its result as Claude Code 2.1.335 logs them (names and text made up). `diff` = its `bashEditDiff`, null = none.
    fn bash(id: &str, cwd: &str, cmd: &str, at: [&str; 2], out: &str, diff: Value) -> [Value; 2] {
        let mut r = json!({"stdout":out,"stderr":"","interrupted":false,"isImage":false,"noOutputExpected":false});
        if !diff.is_null() { r["bashEditDiff"] = diff; }
        [json!({"parentUuid":"p1","isSidechain":false,"type":"assistant","timestamp":at[0],"cwd":cwd,"message":{"role":"assistant","content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":cmd,"description":"d"}}]}}),
            json!({"parentUuid":"p2","isSidechain":false,"promptId":"q","type":"user","message":{"role":"user","content":[{"tool_use_id":id,"type":"tool_result","content":out,"is_error":false}]},"timestamp":at[1],"toolUseResult":r,"sandboxed":false,"userType":"external","entrypoint":"sdk-cli","cwd":cwd,"version":"2.1.335"})]
    }
    const LONG: std::time::Duration = std::time::Duration::from_secs(600);
    fn hunk(old: &str, new: &str) -> Value { json!([{"oldStart":8,"oldLines":2,"newStart":8,"newLines":2,"lines":[" same",format!("-{old}"),format!("+{new}")]}]) }

    #[test]
    fn shell_files_from_the_log_line() {
        use crate::code::parse_lines;
        let t = ["2026-12-14T10:00:00.000Z", "2026-12-14T10:00:02.500Z"];
        let cmd = "python - <<'EOF'\np = \"src/ui/a.rs\"\ns = open(p).read().replace('x', 'y')\nopen(p, 'w').write(s)\nopen('docs\\\\new.md', 'w').write(s)\nopen('tools/far.py', 'w')\nEOF";
        let mut l = bash("t1", "D:\\Proj", cmd, t, "ok", json!({
            "files":[{"filePath":"D:\\Proj\\src\\ui\\a.rs","hunks":hunk("x", "y")},{"filePath":"D:\\Proj\\docs\\new.md","created":true,"hunks":hunk("p", "q")},{"filePath":"D:\\Proj\\src\\core\\a.rs","hunks":hunk("n", "m")}],
            "moreFiles":1,"changedFiles":["D:\\Proj\\src\\ui\\a.rs","D:\\Proj\\tools\\far.py","D:\\Proj\\notes.md"],"createdFiles":["D:\\Proj\\docs\\new.md"],"screened":false})).to_vec();
        let e = parse_lines(&l);
        assert_eq!(e.iter().map(|e| (e.path.as_str(), e.counts(), e.created)).collect::<Vec<_>>(), [("D:\\Proj\\src\\ui\\a.rs", (1, 1), false), ("D:\\Proj\\docs\\new.md", (1, 1), true), ("D:\\Proj\\tools\\far.py", (0, 0), false)],
            "another folder's a.rs and notes.md are other chats' files");
        assert_eq!((e[0].tool_id.as_str(), e[0].tool.as_str(), e[0].state, e[0].secs(), e[0].hunks[0].new_start), ("t1", "Bash", crate::code::State::Done, Some(2.5), 8));
        let mut touched = vec!["src/ui/a.rs".to_string()];
        add_shell_edits(&mut touched, &e, "d:/proj");
        assert_eq!(touched, ["src/ui/a.rs", "docs/new.md", "tools/far.py"]);
        // The line written twice, an `unavailable` record, a shape nobody knows, a failed command: nothing (more).
        l.extend(l.clone());
        assert_eq!(parse_lines(&l).len(), 3);
        for d in [json!({"files":[],"moreFiles":0,"unavailable":true,"changedFiles":["D:\\Proj\\src\\ui\\a.rs"]}), json!([1]), json!({"files":"x","changedFiles":[{"p":1}]})] { assert!(parse_lines(&bash("t2", "D:\\Proj", cmd, t, "", d)).is_empty()); }
        l = bash("t3", "D:\\Proj", cmd, t, "", Value::Null).to_vec();
        l[1]["toolUseResult"] = json!("Error: Exit code 1");
        assert!(parse_lines(&l).is_empty());
    }

    /// By hand, on real transcripts: `CHATS=<a.jsonl;b.jsonl> cargo test shell_files_of_real_chats -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn shell_files_of_real_chats() {
        let mut repos = Repos::default();
        for f in std::env::var("CHATS").unwrap_or_default().split(';').filter(|f| !f.is_empty()) {
            let mut p = crate::code::Parser::default();
            p.feed_jsonl(&std::fs::read_to_string(f).unwrap());
            let logged = crate::code::files(&p.edits).len();
            let t = std::time::Instant::now();
            p.look(&mut repos, LONG);
            println!("{f}: {logged} files from the log, {} with disk and git ({} ms)", crate::code::files(&p.edits).len(), t.elapsed().as_millis());
            for x in crate::code::files(&p.edits) { println!("  {} +{} -{} ({} edits)", x.path, x.added, x.removed, x.edits.len()); }
        }
    }

    #[test]
    fn a_command_names_a_file() {
        let p = "F:\\My Game\\src\\Back\\mod.rs";
        for t in ["sed -i s/a/b/ src/back/mod.rs", "f = 'F:\\\\My Game\\\\src\\\\back\\\\mod.rs'", "\"/f/My Game/src/Back/mod.rs\"", "cd src/ui; x ../back/mod.rs", "cd src/back && x mod.rs.", "x $D/mod.rs", "x \"${D}/mod.rs\"", "x \"$(pwd)/mod.rs\"", "x ../mod.rs"] { assert!(names(&plain(t), p), "{t}"); }
        for t in ["x src/ui/mod.rs", "x my-mod.rs", "x mod.rs.bak", "x mod.rsx", "x other/back/mod.rs", "x feedback/mod.rs", "cargo build"] { assert!(!names(&plain(t), p), "{t}"); }
        assert!(!names("cargo build", "F:\\My Game\\build") && names("x out/build", "F:\\My Game\\out\\build"));
    }

    #[test]
    fn diff_text_to_patches() {
        let d = "diff --git a/src/a b.rs b/src/a b.rs\nindex 1..2 100644\n--- a/src/a b.rs\t\n+++ b/src/a b.rs\t\n@@ -3 +3,2 @@ fn x\n--- a/no.rs\n+++ b/no.rs\n+two\n\\ No newline at end of file\n@@ -9,2 +10,1 @@\n same\n-gone\ndiff --git a/new.md b/new.md\nnew file mode 100644\n--- /dev/null\n+++ b/new.md\n@@ -0,0 +1 @@\n+hi\ndiff --git a/old.md b/old.md\ndeleted file mode 100644\n--- a/old.md\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n";
        let p = patches(d);
        assert_eq!(p.len(), 3);
        assert_eq!(p["src/a b.rs"], (false, json!([{"oldStart":3,"newStart":3,"lines":["--- a/no.rs","+++ b/no.rs","+two"]},{"oldStart":9,"newStart":10,"lines":[" same","-gone"]}])));
        assert_eq!((p["new.md"].0, &p["old.md"].1[0]["lines"]), (true, &json!(["-bye"])));
    }

    /// The other kind of log line, with no `bashEditDiff`: a tracked file the command names and that was written while it ran, then the chat's own commit.
    #[test]
    fn shell_files_from_disk_and_commits() {
        let dir = std::env::temp_dir().join(format!("catz-shell-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let root = dir.to_string_lossy().into_owned();
        let git = |a: &[&str], date: &str| { let o = Command::new("git").current_dir(&dir).env("GIT_AUTHOR_DATE", date).env("GIT_COMMITTER_DATE", date).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "core.hooksPath=none"]).args(a).output().unwrap(); assert!(o.status.success(), "{a:?} {}", String::from_utf8_lossy(&o.stderr)); };
        let put = |f: &str, t: &str, at: &str| { let p = dir.join(f); std::fs::write(&p, t).unwrap(); let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(crate::util::parse_iso(at).unwrap() as u64); std::fs::File::options().write(true).open(&p).unwrap().set_modified(at).unwrap(); };
        let t = |m: u32| format!("2026-12-14T10:{m:02}:00Z");
        for f in ["src/A.rs", "src/b.rs", "src/late.rs", "c.md"] { put(f, "one\n", &t(0)); }
        git(&["init", "-q"], &t(0)); git(&["add", "."], &t(0)); git(&["commit", "-qm", "start"], &t(0));

        let mut repos = Repos::default();
        let mut p = crate::code::Parser::default();
        let feed = |p: &mut crate::code::Parser, l: [Value; 2]| for e in &l { p.feed(e); };
        // Written during the command: A.rs. After it: late.rs. Not named: c.md. Not written: b.rs.
        put("src/A.rs", "two\n", &t(2)); put("src/late.rs", "two\n", &t(5)); put("c.md", "two\n", &t(2));
        feed(&mut p, bash("t1", &root, "cd src; python - <<'E'\nfor f in ('a.rs', 'b.rs', 'late.rs', 'none.rs'): fix(f)\nE", [&t(1), &t(3)], "", Value::Null));
        assert!(p.edits.is_empty());
        assert!(p.look(&mut repos, LONG));
        let seen = |p: &crate::code::Parser| p.edits.iter().map(|e| (e.tool_id.clone(), crate::code::short_path(&e.path, &root), e.counts())).collect::<Vec<_>>();
        let named = ("t1".to_string(), "src/A.rs".to_string(), (0, 0));
        assert_eq!(seen(&p), [named.clone()]);
        assert!(!p.look(&mut repos, LONG), "each command is looked at once");

        // Its own commit (the message in a heredoc) brings the lines; another chat's, made while this command ran, is not its.
        git(&["commit", "-qm", "feat: \"both\" files", "--", "src/A.rs", "src/late.rs"], &t(7));
        put("src/b.rs", "two\n", &t(8)); git(&["commit", "-qm", "fix: not ours", "--", "src/b.rs"], &t(8));
        feed(&mut p, bash("t2", &root, "cargo test && git commit -qm \"feat: \\\"both\\\" files\" -- src", [&t(6), &t(9)], "", Value::Null));
        assert!(p.look(&mut repos, LONG));
        assert_eq!(seen(&p), [named, ("t2".into(), "src/A.rs".into(), (1, 1)), ("t2".into(), "src/late.rs".into(), (1, 1))]);
        // A message that isn't in the command: the only commit made meanwhile, named in the output. Files with lines of their own aren't counted twice.
        put("c.md", "three\n", &t(11)); put("src/A.rs", "three\n", &t(11)); git(&["commit", "-qam", "docs: from a file"], &t(12));
        let sha = git_out(&root, &["rev-parse", "--short", "HEAD"]).unwrap();
        feed(&mut p, bash("t3", &root, "git commit -qaF msg.txt; git log --oneline -1", [&t(11), &t(13)], &format!("{} docs: from a file", sha.trim()), Value::Null));
        let mut repos = Repos::default(); // (commits are read once per moment, and these are dated back)
        assert!(p.look(&mut repos, LONG));
        assert_eq!(seen(&p)[3..], [("t3".into(), "c.md".into(), (1, 1)), ("t3".into(), "src/A.rs".into(), (1, 1))], "A.rs changed again");
        // What the chat already shows isn't counted again: here all of a new file but one line touched up since.
        put("new.md", "a\nb\nc\nd\n", &t(21)); git(&["add", "new.md"], &t(21)); git(&["commit", "-qm", "docs: new"], &t(21));
        let mut repos = Repos::default();
        feed(&mut p, bash("t5", &root, "cat > new.md", [&t(19), &t(20)], "", json!({"files":[{"filePath":format!("{root}\\new.md"),"created":true,"hunks":[{"oldStart":0,"newStart":1,"lines":["+a","+b","+c","+e"]}]}]})));
        feed(&mut p, bash("t6", &root, "git commit -qm 'docs: new'", [&t(21), &t(22)], "", Value::Null));
        p.look(&mut repos, LONG);
        assert_eq!(seen(&p)[5..], [("t5".into(), "new.md".into(), (4, 0))]);
        feed(&mut p, bash("t4", &root, "git commit -qaF msg.txt", [&t(11), &t(13)], "", Value::Null));
        assert!(!p.look(&mut repos, LONG), "no word of whose commit it was");
        let _ = std::fs::remove_dir_all(&dir);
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
