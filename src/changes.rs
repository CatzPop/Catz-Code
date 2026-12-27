//! Changes view (git diff of a chat's work): which files a chat touched, which of them lie outside its board step's `Files:` line, and their `git diff`.
//! Pure parsing except `diff`, which runs git (backend threads only, never the UI thread).
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use crate::git::{records, CALM, NESTED, NO_LAZY_FETCH, PATCH, SAFE};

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
enum Tok { Cmd(Vec<Word>, usize), /** a `>` or `>>` writes to it */ Into(Word), /** `(` and `)`: a Bash subshell, its `cd` ends with it */ Open, Close }

/// Split a Bash / PowerShell (`ps`) command text into its simple commands, each with where it ends in the text. Comments, heredoc bodies and here-strings are left out.
/// `nested` = inside a `$(`: ends after the `)` that closes it.
#[allow(unused_assignments)] // the macros reset the word's state also where nothing reads it again
fn lex(c: &[char], i: &mut usize, ps: bool, nested: bool) -> Vec<(Tok, usize)> {
    let mut out = vec![];
    let mut words: Vec<Word> = vec![];
    let (mut w, mut open, mut known) = (String::new(), false, true); // the word being read
    let (mut redirect, mut into) = (false, false); // the next word is a redirect's target; one that is written
    let mut heredocs: Vec<String> = vec![];
    let (mut depth, mut start) = (0, 0); // `start`: where the command's first word begins
    macro_rules! word { () => {{ if open { let t = std::mem::take(&mut w); if !std::mem::take(&mut redirect) { words.push(known.then_some(t)); } else if into { out.push((Tok::Into(known.then_some(t)), *i)); } open = false; known = true; } }} }
    macro_rules! end { () => {{ word!(); redirect = false; if !words.is_empty() { out.push((Tok::Cmd(std::mem::take(&mut words), start), *i)); } }} }
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while *i < c.len() {
        let ch = c[*i];
        if words.is_empty() && !open { start = *i; }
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
                (redirect, into) = (true, ch == '>');
            }
            '&' if at(*i) == '>' => word!(),
            ';' | '|' | '&' => end!(),
            '{' | '}' if ps => end!(),
            '(' => { end!(); depth += 1; out.push((Tok::Open, *i)); }
            ')' => { end!(); if depth == 0 && nested { return out; } depth -= 1; out.push((Tok::Close, *i)); }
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
fn command_paths(cmd: &str, cwd: &str, ps: bool) -> Vec<String> { command_walk(cmd, cwd, ps).paths }

/// What a command's text says: `paths` = [`command_paths`], `dirs` = every folder it works in as far as it is known (`cwd`, then each `cd` and
/// `git -C`, in order), `lost` = the text of what runs in a folder that can't be known (after `cd $x/src`), `loose` = as `paths`, but seen from such a
/// folder, `into` = what a `>` writes, `git` = the git commands it runs (`commit`, `revert`), `commits` = the folder of each `git commit` (None = not known) and its text,
/// `script` = it runs a script, which can write any file it is given.
#[derive(Clone, Debug, Default)]
struct Walk { paths: Vec<String>, dirs: Vec<String>, lost: String, loose: Vec<String>, into: Vec<String>, git: Vec<String>, commits: Vec<(Option<String>, String)>, script: bool }

/// Does the simple command `words` run a script or a program that runs one (`python fix.py`, `nice -n 19 node x.js`, `./fix.sh`)? Not a test run or a
/// checker, which only reads the files it is given, unless it updates snapshots: that is told by the program, or by what an interpreter or launcher starts
/// (`python -u -m pytest`, `uv run pytest`), never by a script's arguments: what a script does with its files can't be known.
fn runs_script(words: &[Word]) -> bool {
    let base = |w: &str| { let w = w.replace('\\', "/").to_lowercase(); w.rsplit('/').next().unwrap_or("").trim_end_matches(".exe").to_string() };
    let starter = |n: &str| n.starts_with("python") && !n.ends_with(".py") || matches!(n, "py" | "uv" | "node" | "deno" | "bun" | "tsx" | "npx" | "perl" | "ruby" | "php" | "bash" | "sh" | "pwsh" | "powershell");
    let reader = |n: &str| matches!(n.trim_end_matches(".js").trim_end_matches(".mjs").trim_end_matches(".py"), "pytest" | "unittest" | "jest" | "vitest" | "mypy" | "pylint" | "flake8");
    let mut it = words.iter().map(|w| w.as_deref().unwrap_or(""));
    let mut wrapped = false;
    let name = loop {
        let Some(w) = it.next() else { return false };
        let n = base(w);
        if matches!(n.as_str(), "nice" | "nohup" | "timeout" | "time" | "env" | "exec") { wrapped = true; continue; }
        // (`env -u NAME`, `timeout -s KILL`)
        if wrapped && matches!(w, "-u" | "-s") { it.next(); continue; }
        if wrapped && (w.starts_with('-') || w.starts_with(|c: char| c.is_ascii_digit()) || w.contains('=')) { continue; }
        break n;
    };
    if !starter(&name) && !matches!(name.rsplit_once('.').map_or("", |x| x.1), "py" | "sh" | "js" | "mjs" | "ts" | "ps1" | "rb" | "pl" | "bat" | "cmd") { return false; }
    let mut what = name;
    while starter(&what) || matches!(what.as_str(), "run" | "x" | "exec" | "tool" | "coverage") {
        let Some(w) = it.next() else { return true };
        // An option, and the value of one that takes it as a word of its own.
        if matches!(w, "-W" | "-X" | "-p" | "-r" | "-w" | "--with" | "--python" | "--package" | "--extra" | "--group" | "--project" | "--directory" | "--require" | "--import" | "--source") { it.next(); }
        if !w.starts_with('-') { what = base(w); }
    }
    let shots = matches!(what.trim_end_matches(".js").trim_end_matches(".mjs"), "jest" | "vitest");
    !reader(&what) || it.any(|w| shots && w == "-u" || w.starts_with("--") && (w.contains("update") || w.contains("snapshot")))
}

/// A path seen from a folder that can't be known, for `Walk::loose`. No pattern: it would be every folder's files.
fn loose_name(n: &str) -> Option<String> {
    let n = n.replace('\\', "/");
    let n = n.trim_start_matches("./");
    (!n.is_empty() && !n.contains(['*', '?', '{', ':']) && !n.split('/').any(|s| s == "..")).then(|| n.to_string())
}

fn command_walk(cmd: &str, cwd: &str, ps: bool) -> Walk {
    let mut out = vec![];
    let (mut git, mut lost, mut loose, mut into, mut script_run) = (vec![], String::new(), vec![], vec![], false);
    let (mut dirs, mut commits) = (vec![cwd.to_string()], vec![]);
    let mut cwd: Option<String> = Some(cwd.to_string());
    let mut back = cwd.clone(); // where `cd -` goes
    let (mut subshells, mut pushed) = (vec![], vec![]);
    let chars: Vec<char> = cmd.chars().collect();
    let mut from = 0;
    for (tok, end) in lex(&chars, &mut 0, ps, false) {
        // (A redirect comes before the command it is part of.)
        if let Tok::Into(w) = tok { if let Some(w) = w { match resolve(cwd.as_deref(), &w) { Some(p) => into.push(p), None => loose.extend(loose_name(&w)) } } continue; }
        let text = &chars[from.min(chars.len())..end.min(chars.len())]; // (a heredoc's body comes with what follows it)
        from = end;
        if cwd.is_none() { lost.extend(text); }
        let (words, start) = match tok {
            Tok::Into(_) => continue,
            Tok::Cmd(w, start) => (w, start),
            Tok::Open => { subshells.push(cwd.clone()); continue; }
            Tok::Close => { if let Some(c) = subshells.pop() { if !ps { cwd = c; } } continue; }
        };
        // `do cp a b`, `X=1 cp a b`: the command is the word after.
        let env = |w: &str| w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let skip = words.iter().take_while(|w| w.as_deref().is_some_and(|w| matches!(w, "do" | "then" | "else" | "if" | "while" | "{" | "!") || env(w))).count();
        let words = &words[skip..];
        script_run |= runs_script(words);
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
            if dir.is_none() && cwd.is_some() { lost.extend(text); lost.push('\n'); }
            git.extend(rest.first().cloned().flatten());
            if matches!(rest.first(), Some(Some(v)) if v == "commit") { commits.push((dir.clone(), chars[start..end.min(chars.len())].iter().collect())); }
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
                // (`cd` alone and `cd $x`: not known.)
                let to = match args.last() { Some(Some(p)) if p == "-" => back.clone(), Some(Some(p)) => resolve(cwd.as_deref(), p), _ => None };
                back = std::mem::replace(&mut cwd, to);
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
            let Some(p) = resolve(dir.as_deref(), &n) else { loose.extend(loose_name(&n)); continue };
            // `/q` is a flag, `/dev/null` no file; a `:` that isn't the drive's is `Env:X`.
            if p.starts_with('/') && !p.contains('.') || p.char_indices().any(|(i, c)| c == ':' && i != 1) { continue; }
            out.push(p);
        }
    }
    if cwd.is_none() { lost.extend(&chars[from.min(chars.len())..]); }
    Walk { paths: out, dirs, lost, loose, into, git, commits, script: script_run }
}

/// Add the files the shell changed (full paths, `code::Parser::touched`) to a chat's touched paths, named as [`add_touched`] does.
pub fn add_shell_paths(out: &mut Vec<String>, paths: &[String], project: &str) {
    let mut had: HashSet<String> = out.iter().cloned().collect();
    for p in paths { let p = norm(p, project); if !p.is_empty() && had.insert(p.clone()) { out.push(p); } }
}

/// Can this command have written the file `path` (full), as far as its text tells: does it name it, or run a script, which can write any file?
pub fn may_have_written(cmd: &str, cwd: &str, ps: bool, path: &str) -> bool { let n = Named::new(cmd, cwd, ps); n.walk.script || n.has(path) }

/// Did this command write the file `path` (full), as far as its text alone tells: by itself (`sed -i`, `mv`, a `>`), or as a script that names it? Of a script
/// a path that isn't whole counts only in the repos (or folders) the command works in: `src/a.rs` is in many. For a log without the result's details, as a subagent's
/// is; looks for the repos on the disk.
pub fn wrote_by_text(cmd: &str, cwd: &str, ps: bool, path: &str) -> bool {
    let (n, full) = (Named::new(cmd, cwd, ps), plain(path));
    let whole = || n.text.contains(&full) || full.split_once(":/").is_some_and(|(d, p)| n.text.contains(&format!("/{d}/{p}")));
    let near = || n.dirs.iter().any(|d| { let r = repo_root(d).map_or_else(|| d.clone(), |r| plain(&r)); full.strip_prefix(r.trim_end_matches('/')).is_some_and(|x| x.starts_with('/')) });
    n.writes(path) || n.walk.script && n.has(path) && (whole() || !n.lost.is_empty() || near())
}

/// Can this command have changed files at all, or committed? By the obvious forms: a script, a `>`, `rm` and its like, the git commands that do.
pub fn may_write(cmd: &str, cwd: &str, ps: bool) -> bool {
    let w = command_walk(cmd, cwd, ps);
    // (`2>&1` reads as a file `1`.)
    let nowhere = |p: &str| p.starts_with("/dev/") || p.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("nul") || n.chars().all(|c| c.is_ascii_digit()));
    w.script || !w.paths.is_empty() || !w.loose.is_empty() || w.into.iter().any(|p| !nowhere(p))
        || w.git.iter().any(|g| matches!(g.as_str(), "commit" | "revert" | "cherry-pick" | "am" | "apply" | "merge" | "pull" | "rebase" | "checkout" | "switch" | "restore" | "reset" | "stash" | "clean"))
}

pub fn is_shell(tool: &str) -> bool { matches!(tool, "Bash" | "PowerShell") }

/// A file one shell command changed. `patch` = its hunks as a `structuredPatch`, null when nobody logged them.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellFile { pub path: String, pub created: bool, pub patch: Value }

/// A finished shell command. `files` = what Claude Code logged for it (`bashEditDiff`) and the command names; times in ms (0 = unknown).
/// `background` = it runs on: it comes once more, from [`Shells::ended`], when it is over (`late`).
#[derive(Clone, Debug)]
pub struct ShellRun { pub id: String, pub tool: String, pub start: f64, pub end: f64, pub files: Vec<ShellFile>, pub background: bool, cmd: String, cwd: String, out: String, late: bool, /** the repos of listed projects (real paths) it went into where git is off until the user trusts them (`trust`) or takes a file away that leads to another PC (`git::far`): this waits for that */ asks: Vec<PathBuf>, /** what it did elsewhere is answered: only `asks` is left */ part: bool, /** it ran in the background and ended with an error */ failed: bool, /** the last look at this: the repos it was about, git's failures there (`Repos::fails`), and how many looks saw a new one */ fails: Option<(Vec<String>, u32, u32)> }

/// Pairs the shell calls of a transcript with their results, line by line.
#[derive(Clone, Default)]
pub struct Shells { open: HashMap<String, (String, String, String, f64)>, seen: HashSet<String>, /** by call id: commands that run on in the background */ running: HashMap<String, ShellRun> }

impl ShellRun {
    /// It went into a project where git is off until the user trusts it: ask `Repos::more` again after that, also when it had an answer for the rest.
    pub fn waits(&self) -> bool { !self.asks.is_empty() }
    /// It has had an answer for the repos git may be asked in.
    pub fn answered(&self) -> bool { self.part }
    /// Is this the last look at a background command, now that it is over?
    pub fn late(&self) -> bool { self.late }
    /// Does it bring in commits from elsewhere? Then `Repos::more` needs the lines its log has, to tell which of its files those wrote.
    pub fn brings(&self) -> bool { ["merge", "pull", "rebase"].iter().any(|v| self.cmd.contains(v)) }
    /// When it ran, what it says and which files the log has for it, for `Repos::shells`. None = by its text it writes nothing, or it
    /// failed in the background: how far it came isn't known.
    pub fn trace(&self) -> Option<std::sync::Arc<ShellRun>> {
        (!self.failed && may_write(&self.cmd, &self.cwd, self.tool == "PowerShell")).then(|| std::sync::Arc::new(ShellRun { id: self.id.clone(), tool: self.tool.clone(), start: self.start, end: self.end, files: self.files.iter().map(|f| ShellFile { path: f.path.clone(), created: f.created, patch: Value::Null }).collect(), background: self.background, cmd: self.cmd.clone(), cwd: self.cwd.clone(), out: String::new(), late: self.late, asks: vec![], part: false, failed: false, fails: None }))
    }
}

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
            let named = Named::new(&cmd, &cwd, tool == "PowerShell");
            let list = |k: &str| d[k].as_array().into_iter().flatten().filter_map(|p| p.as_str()).collect::<Vec<_>>();
            let made = list("createdFiles");
            let with_hunks = d["files"].as_array().into_iter().flatten().filter_map(|f| Some((f["filePath"].as_str()?, f["created"].as_bool() == Some(true), f["hunks"].clone())));
            // Hunks come for the first few files only; the rest are just names.
            for (p, created, patch) in with_hunks.chain(["changedFiles", "createdFiles", "deletedFiles"].into_iter().flat_map(list).map(|p| (p, false, Value::Null))) {
                if files.iter().any(|f| same(&f.path, p)) || !named.has(p) { continue; }
                files.push(ShellFile { path: p.into(), created: created || made.contains(&p), patch });
            }
        }
        // (A failed command's result is plain text.)
        let out = ["stdout", "stderr"].iter().filter_map(|k| r[*k].as_str()).chain(r.as_str()).collect::<Vec<_>>().join("\n");
        let background = r["backgroundTaskId"].is_string();
        let run = ShellRun { id: id.into(), tool, start, end: stamp(e), files, background, cmd, cwd, out, late: false, asks: vec![], part: false, failed: false, fails: None };
        // (What it waits with needs the paths, not the lines.)
        if background { self.running.insert(id.into(), ShellRun { files: run.files.iter().map(|f| ShellFile { path: f.path.clone(), created: f.created, patch: Value::Null }).collect(), ..run.clone() }); }
        Some(run)
    }

    /// The log of the background command `id` had `gone` among its files, but its merge wrote them (`Found::brought`): what it writes to them after that is new.
    pub fn forget(&mut self, id: &str, gone: impl Fn(&str) -> bool) { if let Some(r) = self.running.get_mut(id) { r.files.retain(|f| !gone(&f.path)); } }

    #[cfg(test)]
    pub fn running(&self) -> usize { self.running.len() }

    /// The background commands the line `e` says are over (a `<task-notification>`: queued while Claude works, else a user message).
    /// A command that was stopped is mostly a server, up for hours in which others wrote the files it names: it doesn't come back.
    pub fn ended(&mut self, e: &Value) -> Vec<ShellRun> {
        if self.running.is_empty() { return vec![]; }
        let c = &e["message"]["content"];
        let texts = match e["type"].as_str() {
            Some("user") => c.as_str().into_iter().chain(c.as_array().into_iter().flatten().filter_map(|b| b["text"].as_str())).collect(),
            Some("queue-operation") => e["content"].as_str().into_iter().collect(),
            Some("attachment") => e["attachment"]["prompt"].as_str().into_iter().collect::<Vec<_>>(),
            _ => vec![],
        };
        let mut out = vec![];
        // (One text can hold several.)
        for t in texts.into_iter().filter(|t| t.trim_start().starts_with("<task-notification")).flat_map(|t| t.split("<task-notification>")) {
            let tag = |k: &str| t.split_once(&format!("<{k}>")).and_then(|(_, r)| r.split_once(&format!("</{k}>"))).map(|(v, _)| v.trim());
            let (Some(id), Some(status)) = (tag("tool-use-id"), tag("status")) else { continue };
            if let Some(run) = self.running.remove(id).filter(|_| matches!(status, "completed" | "failed")) { out.push(ShellRun { end: stamp(e), background: false, late: true, failed: status == "failed", ..run }); }
        }
        out
    }
}

fn stamp(e: &Value) -> f64 { e["timestamp"].as_str().and_then(crate::util::parse_iso).unwrap_or(0.0) }
fn same(a: &str, b: &str) -> bool { crate::util::norm_path(a) == crate::util::norm_path(b) }

/// A command's text to look for paths in: lower case, `/` for `\` and for an escaped `\\`.
fn plain(cmd: &str) -> String { cmd.replace('\\', "/").replace("//", "/").to_lowercase() }

/// What a command (scripts in it included) says about files.
struct Named { /** its [`plain`] text; with escapes in it also as the shell reads it (`My\ Notes.md`) */ text: String, /** the folders it works in, as [`plain`] full paths */ dirs: Vec<String>, /** the files it changes by name or pattern ([`command_paths`]), the same way */ paths: Vec<String>, /** `walk.lost` as `text` */ lost: String, walk: Walk }

impl Named {
    fn new(cmd: &str, cwd: &str, ps: bool) -> Named {
        let walk = command_walk(cmd, cwd, ps);
        let full = |v: &[String]| v.iter().filter_map(|p| resolve(None, p)).map(|p| plain(&p)).collect::<Vec<_>>();
        let (dirs, paths) = (full(&walk.dirs), full(&walk.paths));
        let text = |cmd: &str| {
            let mut text = plain(cmd);
            // `\ `, `\[`: an escape, or a Windows path's own `\` before such a name. Both are looked at.
            let (mut read, mut it) = (String::new(), cmd.chars().peekable());
            while let Some(c) = it.next() { if c != '\\' || !it.peek().is_some_and(|n| matches!(n, ' ' | '[' | ']' | '(' | ')' | '+' | '&' | '\'')) { read.push(c); } }
            if read.len() < cmd.len() { text.push('\n'); text.push_str(&plain(&read)); }
            text
        };
        Named { text: text(cmd), dirs, paths, lost: text(&walk.lost), walk }
    }

    /// Does the command name the file with the full path `path`? By its whole path or the end of it from a folder's start (`src/a.rs`, `$D/a.rs`), but
    /// not as another folder's file of the same name (`other/a.rs`); by its name alone only in a folder the command works in or names (any, where it is in one that can't be known); as an
    /// argument or by the pattern of a command that changes files (`sed -i src/*.rs`).
    fn has(&self, path: &str) -> bool {
        let (text, full) = (&self.text, plain(path));
        if self.paths.iter().any(|p| *p == full || pattern(p, &full)) { return true; }
        let (folder, base) = full.rsplit_once('/').unwrap_or(("", &full));
        if base.is_empty() { return false; }
        let part = name_char;
        let git_bash = full.split_once(":/").map(|(d, p)| format!("/{d}/{p}")); // `/f/x` is `f:/x`
        // A name without a dot is mostly just a word (`cargo build`): in quotes, written to, or when no command is spelled like it (`Makefile`) it is a file.
        let odd = base.contains('.') || path.rsplit(['/', '\\']).next().is_some_and(|n| n.contains(char::is_uppercase));
        let lost = || self.lost.match_indices(base).any(|(i, _)| !self.lost[..i].ends_with(|c| part(c) || c == '/') && !self.lost[i + base.len()..].starts_with(name_char));
        text.match_indices(base).any(|(i, _)| {
            let end = i + base.len();
            let mut after = text[end..].chars();
            match after.next() { Some('.') => if after.next().is_some_and(char::is_alphanumeric) { return false; }, Some(c) if part(c) => return false, _ => {} }
            [Some(&full), git_bash.as_ref()].into_iter().flatten().any(|p| {
                let n: usize = p.chars().rev().zip(text[..end].chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
                if n == p.len() { return true; }
                let (left, hit) = p.split_at(p.len() - n);
                if left.ends_with('/') && !text[..end - n].ends_with(part) {
                    if hit.contains('/') { return true; }
                    let word = odd || text[..i].ends_with(['"', '\'']) && text[end..].starts_with(['"', '\'']) || text[..i].trim_end_matches(' ').ends_with('>');
                    return word && (lost() || self.dirs.iter().any(|d| d == folder) || self.names_folder(folder));
                }
                let Some(s) = hit.find('/') else { return false };
                // What stands before the last `/` they share: nothing known (`"$(x)/`, `{root}/`), a dot folder or a variable.
                let before = &text[..end - (n - s)];
                let dir = before.rsplit(|c| !part(c)).next().unwrap_or("");
                if matches!(dir, "." | "..") && !hit[s + 1..].contains('/') {
                    // `../a.rs`: which folder that is can be worked out.
                    let from = before.rfind(|c| !(part(c) || c == '/')).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
                    return before[from..].starts_with('/') || before[..from].ends_with(['$', '%', '}', ')']) || self.dirs.iter().any(|d| resolve(Some(d), &before[from..]).is_some_and(|d| d == folder));
                }
                matches!(dir, "" | "." | "..") || before[..before.len() - dir.len()].ends_with(['$', '%'])
            })
        })
    }

    /// Is the file with the full path `path` one the command writes by itself, not only names: as an argument of `sed -i`, `mv`..., or with a `>`?
    fn writes(&self, path: &str) -> bool {
        let full = plain(path);
        self.paths.iter().any(|x| *x == full || pattern(x, &full)) || self.walk.into.iter().any(|x| plain(x) == full)
            || self.walk.loose.iter().any(|x| full.strip_suffix(&plain(x)).is_some_and(|r| r.ends_with('/')))
    }

    /// Is `folder` (a [`plain`] full path) written in the command, whole or as seen from a folder it works in?
    fn names_folder(&self, folder: &str) -> bool {
        let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':');
        let has = |f: &str| !f.is_empty() && self.text.match_indices(f).any(|(i, _)| {
            let mut after = self.text[i + f.len()..].trim_start_matches('/').chars();
            !self.text[..i].trim_end_matches("./").ends_with(part) && match after.next() { Some('.') => !after.next().is_some_and(part), Some(c) => !part(c), None => true }
        });
        has(folder) || folder.split_once(":/").is_some_and(|(d, p)| has(&format!("/{d}/{p}"))) || self.dirs.iter().any(|d| folder.strip_prefix(d.as_str()).and_then(|r| r.strip_prefix('/')).is_some_and(has))
    }
}

/// Does the shell pattern `p` (`src/*.rs`, `a?.md`, `{a,b}.rs`) stand for the file `path`? A `*` stays in its folder, `**` doesn't. False without one of these.
fn pattern(p: &str, path: &str) -> bool {
    if !p.contains(['*', '?', '{']) { return false; }
    if let Some((a, r)) = p.split_once('{') { if let Some((list, z)) = r.split_once('}') { return list.split(',').any(|x| { let one = format!("{a}{x}{z}"); one == path || pattern(&one, path) }); } }
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', b'/', r @ ..] => go(r, s) || s.iter().enumerate().any(|(i, c)| *c == b'/' && go(r, &s[i + 1..])),
            [b'*', r @ ..] => { let r = { let mut r = r; while let [b'*', x @ ..] = r { r = x; } r }; let seg = s.iter().position(|c| *c == b'/').unwrap_or(s.len()); (0..=seg).any(|i| go(r, &s[i..])) }
            [b'?', r @ ..] => s.first().is_some_and(|c| *c != b'/') && go(r, &s[1..]),
            [c, r @ ..] => s.first() == Some(c) && go(r, &s[1..]),
        }
    }
    go(p.as_bytes(), path.as_bytes())
}

/// A commit as the reflog has it (`at` in ms, whole seconds). The committer's time: an amended commit keeps its author's, and both are in there.
/// `how` = what the reflog says of it (`revert: Revert "x"`, `commit (amend): x`), a line per entry. `short` = the id as a command's output has it; git gets
/// the whole one, as it takes a short one for a tag or branch of that name.
#[derive(Clone, Debug)]
struct Made { sha: String, short: String, at: f64, how: String, subject: String, files: Vec<String> }
/// An entry of the reflog as it stands there, newest first: `HEAD` went to `sha` at `at` (ms, whole seconds).
#[derive(Clone, Debug)]
struct Step { sha: String, at: f64, how: String }
/// What the reflog is read for: when that was, its commits, its entries.
struct Log { read: f64, made: Vec<Made>, steps: Vec<Step> }
/// The commits a `git merge`, `pull` or `rebase` went through: from, its first and its last (a rebase goes to the other branch first, then picks).
struct Move { from: String, first: String, last: String }

/// Is a reflog text (`how`) that of `git v`?
fn verb(how: &str, v: &str) -> bool { how.strip_prefix(v).is_some_and(|r| r.starts_with([':', ' '])) }
/// One of a commit made there, not brought in: those of a merge or rebase say `merge x: Fast-forward`, `pull: ...`, `rebase (pick): ...`.
fn made_here(m: &Made) -> bool { m.how.lines().any(|h| ["commit", "revert", "cherry-pick", "am"].iter().any(|v| verb(h, v))) }
/// The reflog and `%ct` have whole seconds.
fn meanwhile(run: &ShellRun, at: f64) -> bool { at >= (run.start / 1000.0).floor() * 1000.0 && at <= run.end }
/// The lines a `structuredPatch` adds and removes.
fn changed_lines(patch: &Value) -> impl Iterator<Item = &str> { patch.as_array().into_iter().flatten().flat_map(|h| h["lines"].as_array().into_iter().flatten()).filter_map(|l| l.as_str()).filter(|l| l.starts_with(['+', '-'])).map(|l| l.trim_end_matches('\r')) }

/// How long a repo's list of tracked files is good for, and the most files of one commit whose lines are read (the rest are only named).
const TRACKED_SECS: u64 = 60;
pub const COMMIT_FILES: usize = 100;

/// A git command that failed or timed out in a repo isn't tried there again for this long, and a shell command goes without its answer after so many failures.
const RETRY_SECS: u64 = 20;
const GIVE_UP: u32 = 3;

/// What `Repos::more` found: the files, the paths of a commit's files past `COMMIT_FILES`, and those of the log's files that aren't the command's after
/// all: its merge brought them.
#[derive(Debug, Default, PartialEq)]
pub struct Found { pub files: Vec<ShellFile>, pub rest: Vec<String>, pub brought: Vec<String> }

/// A repo's tracked paths. `odd` = the names the words of a command can't be looked up by: without a dot, or with a space, `+`, `[`...
#[derive(Default)]
struct Tracked { /** file name (lower case) -> the paths with that name */ by_name: HashMap<String, Vec<String>>, odd: Vec<String> }

/// The characters of a plain file name: what a command's text is cut into words by.
fn name_char(c: char) -> bool { c.is_alphanumeric() || matches!(c, '_' | '-' | '.') }

/// What disk and git say about shell commands, with what was read of each repo. Runs git and waits: backend threads only.
pub struct Repos { tracked: HashMap<String, (std::time::Instant, Tracked)>, made: HashMap<String, Log>, /** root and git command ("" = any: one ran into its time limit) -> how often it failed there, and when last */ fails: HashMap<(String, String), (u32, std::time::Instant)>, retry: std::time::Duration, /** file ([`crate::util::norm_path`]) -> chat, start and end of each Edit or Write that wrote it */ edits: HashMap<String, Vec<(String, f64, f64)>>, /** chat and command ([`Repos::shells`]) */ shells: Vec<(String, std::sync::Arc<ShellRun>)>, /** the listed projects' folders */ projects: Vec<String>, /** the repos git may be asked in (real paths), worked out when first needed */ ours: Option<HashSet<PathBuf>>, /** the repos of listed projects the user hasn't trusted yet (real paths), worked out with `ours` */ asks: HashSet<PathBuf>, /** does a file in this repo of `ours` keep git off (`git::far`)? asked when a command went there */ far: HashMap<PathBuf, bool>, /** what every git command gives: it failed, or it timed out */ #[cfg(test)] broken: Option<GitFail>, /** only this command of it, "" = all */ #[cfg(test)] breaks: &'static str }
impl Default for Repos {
    fn default() -> Repos { Repos { tracked: HashMap::new(), made: HashMap::new(), fails: HashMap::new(), retry: std::time::Duration::from_secs(RETRY_SECS), edits: HashMap::new(), shells: vec![], projects: vec![], ours: None, asks: HashSet::new(), far: HashMap::new(), #[cfg(test)] broken: None, #[cfg(test)] breaks: "" } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum GitFail { Failed, TimedOut }

fn git_out(root: &str, args: &[&str]) -> Result<String, GitFail> {
    if crate::git::may_run(Path::new(root)).is_err() { return Err(GitFail::Failed); }
    let mut c = Command::new("git");
    c.current_dir(root).env("GIT_OPTIONAL_LOCKS", "0").env(NO_LAZY_FETCH.0, NO_LAZY_FETCH.1).args(SAFE).args(["-c", "core.quotePath=false"]).args(args);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
    match crate::util::run_timeout(c, None, crate::git::limit(DIFF_SECS)) { Some((true, out, _)) => Ok(String::from_utf8_lossy(&out).into_owned()), Some((_, _, e)) if e == b"timed out" => Err(GitFail::TimedOut), _ => Err(GitFail::Failed) }
}

/// The repo or worktree a folder is in.
fn repo_root(dir: &str) -> Option<String> {
    if dir.is_empty() { return None; }
    // (`F:` alone is the folder this app is in on that drive.)
    let top = if dir.len() == 2 && dir.ends_with(':') { format!("{dir}/") } else { dir.to_string() };
    Path::new(&top).ancestors().find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok()).map(root_text)
}
/// A folder as [`repo_root`] writes it: `F:/x`, and `F:/` for the top of a drive.
fn root_text(d: &Path) -> String {
    let d = d.to_string_lossy().replace('\\', "/");
    // (`cd /f/x` gives a small drive letter)
    if d.as_bytes().get(1) == Some(&b':') { let rest = d[2..].trim_end_matches('/'); format!("{}:{}", d[..1].to_uppercase(), if rest.is_empty() { "/" } else { rest }) } else { d.trim_end_matches('/').to_string() }
}
/// The full path of a repo's file.
fn in_root(root: &str, file: &str) -> String { format!("{}/{file}", root.trim_end_matches('/')).replace('/', "\\") }

/// The folders that share the repo of `root` (a [`repo_root`]), by their real paths: its main folder and the registered worktrees, read from
/// its own files. Only worktrees whose `.git` points back: another repo may have been put where a removed one was.
fn worktrees(root: &str) -> Vec<PathBuf> {
    let read = |p: PathBuf| std::fs::read_to_string(p).ok().map(|t| t.trim().to_string());
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    // (`join` takes a full path as it is.)
    let pointed = |dir: &Path| crate::util::git_file_dir(dir, &read(dir.join(".git"))?);
    // (Not one on another PC.)
    let named = |dir: &Path, to: &str| crate::util::git_file_dir(dir, &format!("gitdir: {to}"));
    let git = pointed(Path::new(root)).unwrap_or_else(|| Path::new(root).join(".git"));
    let common = read(git.join("commondir")).and_then(|c| named(&git, &c)).unwrap_or_else(|| git.clone());
    let main = real(&common).filter(|c| c.file_name().is_some_and(|n| n == ".git")).and_then(|c| Some(c.parent()?.to_path_buf()));
    std::fs::read_dir(common.join("worktrees")).into_iter().flatten().flatten().filter_map(|e| {
        let own = e.path();
        let file = named(&own, &read(own.join("gitdir"))?)?;
        let dir = file.parent()?;
        if real(&pointed(dir)?)? == real(&own)? { real(dir) } else { None }
    }).chain(main).collect()
}

impl Repos {
    /// The folders of the listed projects. git is asked only in the repos of those the user trusts and the worktrees of these: a repo's config names programs git
    /// starts, and a chat's command also goes into folders that came from somebody else. Call it before each round of `more`.
    pub fn projects(&mut self, paths: impl IntoIterator<Item = String>) { self.projects = paths.into_iter().collect(); self.ours = None; self.far.clear(); }

    /// What the edit tools of the chats wrote: (chat, file, start, end). A file last written by another chat's Edit isn't the shell command's that names it.
    pub fn edits<'a>(&mut self, list: impl IntoIterator<Item = (&'a str, &'a str, f64, f64)>) {
        self.edits.clear();
        for (chat, path, start, end) in list { self.edits.entry(crate::util::norm_path(path)).or_default().push((chat.to_string(), start, end)); }
    }

    /// The finished shell commands of the chats that may have written files (`ShellRun::trace`): what one of these wrote isn't another chat's background script's.
    pub fn shells<'a>(&mut self, list: impl IntoIterator<Item = (&'a str, &'a std::sync::Arc<ShellRun>)>) { self.shells = list.into_iter().map(|(c, r)| (c.to_string(), r.clone())).collect(); }

    /// Is a file (`paths` = the ways to write its path), written at `t` while the background command `run` ran, more likely the work of another chat's shell
    /// command? That one ran then too and writes the file by itself (`sed -i a.rs`), or is a script that is given the file and ran in front. Of one in front
    /// the log must have the file as well: its time from call to result can be mostly the wait for the user's yes, or no. The rest counts for both, as a file
    /// that shows twice is better than one that shows nowhere: two background scripts that are given one file can't be told apart, and what a command
    /// wrote that failed, was stopped or still runs isn't known.
    fn by_other_shell(&self, chat: &str, run: &ShellRun, named: &Named, paths: &[String], t: f64) -> bool {
        run.late && !paths.iter().any(|p| named.writes(p)) && self.shells.iter().filter(|(c, s)| c != chat && t >= s.start && t <= s.end).any(|(_, s)| {
            let n = Named::new(&s.cmd, &s.cwd, s.tool == "PowerShell");
            paths.iter().any(|p| if s.late { n.writes(p) }
                else { (n.writes(p) || n.walk.script && n.has(p)) && s.files.iter().any(|f| paths.iter().any(|p| same(&f.path, p))) })
        })
    }

    /// Did another chat's Edit or Write write this file at `t`?
    pub fn by_other(&self, chat: &str, path: &str, t: f64) -> bool { self.edits.get(&crate::util::norm_path(path)).into_iter().flatten().any(|(c, from, to)| c != chat && t >= *from && t <= *to) }

    fn sort_projects(&mut self) {
        if self.ours.is_some() { return; }
        let (yes, no): (Vec<&String>, Vec<&String>) = self.projects.iter().partition(|p| crate::trust::check(Path::new(p)).is_ok());
        let roots: HashSet<String> = yes.into_iter().filter_map(|p| repo_root(p)).collect();
        self.asks = no.into_iter().filter_map(|p| Some(crate::trust::repo_of(&std::fs::canonicalize(p).ok()?)?.to_path_buf())).collect();
        self.ours = Some(roots.iter().flat_map(|r| worktrees(r)).chain(roots.iter().filter_map(|r| std::fs::canonicalize(r).ok())).collect());
    }
    /// Does this command wait for the user, in all it went into: for the yes to its project's folder, or because a file there keeps git off? (Known once `more` has seen it.)
    pub fn holds(&mut self, run: &ShellRun) -> bool { self.sort_projects(); !run.asks.is_empty() && run.asks.iter().all(|r| self.asks.contains(r) || self.is_far(r)) }
    /// Is git off in `real`, a repo or worktree git may be asked in, for a file that leads to another PC? (Not when that can't be told just now.) Each one by
    /// itself: such a file in the project says nothing about its worktrees.
    fn is_far(&mut self, real: &Path) -> bool {
        if !self.ours.as_ref().is_some_and(|o| o.contains(real)) { return false; }
        *self.far.entry(real.into()).or_insert_with(|| crate::git::far(&crate::trust::plain(real)).is_err_and(|f| !f.file.is_empty()))
    }

    fn is_ours(&mut self, root: &str) -> bool {
        self.sort_projects();
        // (Real paths: a project can be listed through a junction, and git writes the real path of a worktree.)
        std::fs::canonicalize(root).is_ok_and(|r| self.ours.as_ref().is_some_and(|o| o.contains(&r)))
    }

    /// git's answer. None = it failed or took too long, just now or less than `retry` ago (then it isn't asked).
    fn git(&mut self, root: &str, args: &[&str]) -> Option<String> {
        // After a time limit nothing is asked there: the next command would hold the thread as long again.
        let key = |cmd: &str| (root.to_string(), cmd.to_string());
        if ["", args[0]].iter().any(|c| self.fails.get(&key(c)).is_some_and(|f| f.1.elapsed() < self.retry)) { return None; }
        #[cfg(test)] let out = self.broken.filter(|_| ["", args[0]].contains(&self.breaks)).map_or_else(|| git_out(root, args), Err);
        #[cfg(not(test))] let out = git_out(root, args);
        if let Err(why) = out { let f = self.fails.entry(key(if why == GitFail::TimedOut { "" } else { args[0] })).or_insert((0, std::time::Instant::now())); *f = (f.0 + 1, std::time::Instant::now()); }
        out.ok()
    }

    /// The files `run` changed that its log line doesn't have: those of the commits it made, and the tracked files it names that were last
    /// written while it ran. (Written again since: that can't be told any more.) `known` = the changed lines (with their sign) the chat already
    /// shows for a file, None = all of them: a commit holds everything since the one before, so only its hunks that are mostly new count.
    /// None = git didn't answer, or may not run there yet (`holds`): ask again later. (Also when `run` still `waits` after an answer: it went into one more repo, where git is off.) After `GIVE_UP` failures the answer goes without git's part, but not before git was
    /// asked for this very command at the last of them: a failure of another one's git holds up all of them (after three times as many it goes anyway). Of a repo that isn't a listed
    /// project's (`projects`) there is only what the log line says. `chat` = whose command it is.
    pub fn more(&mut self, chat: &str, run: &mut ShellRun, known: impl Fn(&str) -> Option<HashSet<String>>) -> Option<Found> {
        if self.holds(run) { return None; }
        if run.start <= 0.0 || run.end < run.start { return Some(Found::default()); }
        let named = Named::new(&run.cmd, &run.cwd, run.tool == "PowerShell");
        self.sort_projects();
        // A repo can be reached by two paths (a junction): it is asked once, and its files get the path the project is
        // listed by (of these the one of the folder the command started in), so that they count as the project's.
        let mut found: Vec<(PathBuf, Vec<String>)> = vec![];
        let mut asks: Vec<PathBuf> = vec![];
        for d in named.walk.dirs.iter().rev() {
            let Some(r) = repo_root(d).filter(|r| self.is_ours(r)) else { continue };
            let Ok(real) = std::fs::canonicalize(&r) else { continue };
            if self.is_far(&real) { asks.push(real); continue; }
            match found.iter_mut().find(|f| f.0 == real) { Some(f) => f.1.insert(0, r), None => found.push((real, vec![r])) }
        }
        let (roots, spelled): (Vec<String>, Vec<Vec<String>>) = found.into_iter().map(|(real, mut all)| {
            let within = |a: &str, b: &str| Path::new(&crate::util::norm_path(a)).starts_with(crate::util::norm_path(b));
            if let Some(i) = all.iter().position(|r| self.projects.iter().any(|p| within(r, p) || within(p, r))) { let r = all.remove(i); all.insert(0, r); }
            all.push(root_text(&crate::trust::plain(&real)));
            let mut seen = HashSet::new();
            all.retain(|r| seen.insert(crate::util::norm_path(r)));
            (all[0].clone(), all)
        }).unzip();
        if !self.asks.is_empty() { asks.extend(named.walk.dirs.iter().filter_map(|d| std::fs::canonicalize(repo_root(d)?).ok().filter(|r| self.asks.contains(r)))); }
        asks.sort(); asks.dedup();
        if roots.is_empty() && !asks.is_empty() { run.asks = asks; return None; }
        // (Not yet: while it `holds`, a repo git may be asked in wouldn't be asked again after a failure.)
        run.asks = vec![];
        let fails = |s: &Repos| s.fails.iter().filter(|(k, _)| roots.contains(&k.0)).map(|(_, f)| f.0).sum::<u32>();
        // (A folder can have become part of another repo since the last look: that one's failures are no news.)
        let before = fails(self);
        let (seen, looks) = match run.fails.take() { Some((r, seen, looks)) if r == roots => (seen, looks), Some((_, _, looks)) => (fails(self), looks), None => (fails(self), 0) };
        let mut out = Found::default();
        let mut failed = false;
        let makes: Vec<&str> = named.walk.git.iter().map(String::as_str).filter(|v| matches!(*v, "revert" | "cherry-pick" | "am")).collect();
        // What runs into the time limit stops everything else there. So the file lists come first (they are kept), but at the last look the commits.
        let logs = run.cmd.contains("commit") || !makes.is_empty();
        let brings = named.walk.git.iter().any(|v| matches!(v.as_str(), "merge" | "pull" | "rebase"));
        let last = looks + 1 >= GIVE_UP;
        let mut listed: Vec<bool> = vec![];
        if !last { listed = roots.iter().map(|r| self.tracked(r)).collect(); }
        // By root: what its merges went through, and the files that are the command's own all the same.
        let mut moves: Vec<(Vec<Move>, HashSet<String>)> = roots.iter().map(|_| Default::default()).collect();
        if logs || brings {
            let read: Vec<bool> = roots.iter().map(|r| self.read_log(run, r).is_some()).collect();
            if logs { for (all, _) in spelled.iter().zip(&read).filter(|r| *r.1) { failed |= self.commits_of(run, all, &makes, &known, &mut out).is_none(); } }
            if brings {
                for ((r, _), m) in roots.iter().zip(&read).zip(&mut moves).filter(|r| *r.0.1) {
                    m.0 = self.moves(run, r);
                    m.1 = self.made[r].made.iter().filter(|m| made_here(m) && meanwhile(run, m.at)).flat_map(|m| m.files.clone()).collect();
                    if m.0.is_empty() || !named.walk.git.iter().any(|v| v == "commit") { continue; }
                    let Some(own) = self.merged(run, r, &roots, &m.0) else { failed = true; continue };
                    // (A file of two commits, one with a folder and one without, shows in both: better than lines that show nowhere.)
                    for c in own {
                        match gone_folder(&named.walk.commits, &c.subject) { Some(gone) => failed |= self.show(run, r, &[gone], vec![c], &known, &mut out).is_none(), None => m.1.extend(c.files) }
                    }
                }
            }
            failed |= read.contains(&false);
        }
        if last { listed = roots.iter().map(|r| self.tracked(r)).collect(); }
        // A background command can take an hour in which others write the files it only names (`test src/a.rs`): then a file counts when the command
        // writes it by itself, or runs a script, which may (`by_other_shell`).
        let strict = run.late && !named.walk.script;
        let words: HashSet<&str> = named.text.split(|c| !name_char(c)).map(|w| w.trim_end_matches('.')).filter(|w| w.contains('.')).collect();
        let patterns = named.paths.iter().any(|p| p.contains(['*', '?', '{']));
        for (((r, all), listed), (moves, own)) in roots.iter().zip(&spelled).zip(listed).zip(moves) {
            // What a merge may have brought: the path in the repo, the lines the log has, and whether it was last written while the command ran.
            let mut ask: Vec<(String, Value, bool)> = vec![];
            // (A background command's log line is from its start, and was looked at then.)
            if !moves.is_empty() && !run.late {
                for f in &run.files {
                    let Some(p) = all.iter().find_map(|r| { let p = crate::code::short_path(&f.path, r); (p.len() < f.path.len()).then_some(p) }).filter(|p| !own.contains(p)) else { continue };
                    let at = std::fs::metadata(&f.path).ok().filter(|m| m.is_file()).map(|m| crate::util::mtime_ms(&m));
                    ask.push((p, f.patch.clone(), at.is_some_and(|t| t >= run.start && t <= run.end)));
                }
            }
            let logged = ask.len();
            // An older list will do when there is no other: at the last look.
            if !listed { failed = true; }
            let none = Tracked::default();
            let tracked = self.tracked.get(r).filter(|_| listed || last).map_or(&none, |t| &t.1);
            let mut hits: Vec<(String, String)> = vec![];
            let by_word = words.iter().filter_map(|w| tracked.by_name.get(*w)).flatten();
            let odd = tracked.odd.iter().filter(|n| named.text.contains(n.as_str())).filter_map(|n| tracked.by_name.get(n)).flatten();
            let by_pattern = tracked.by_name.values().flatten().filter(|p| patterns && { all.iter().any(|r| { let f = plain(&in_root(r, p)); named.paths.iter().any(|x| pattern(x, &f)) }) });
            for p in by_word.chain(odd).chain(by_pattern) {
                let paths: Vec<String> = all.iter().map(|r| in_root(r, p)).collect();
                // (As the chat's own Edit made meanwhile has it, when there is one: `Parser::look` compares the two.)
                let full = paths.iter().find(|p| self.edits.get(&crate::util::norm_path(p)).is_some_and(|w| w.iter().any(|e| e.0 == chat && e.1 >= run.start && e.1 <= run.end))).cloned().unwrap_or_else(|| in_root(r, p));
                if out.files.iter().chain(&run.files).any(|f| paths.iter().any(|p| same(&f.path, p))) || !paths.iter().any(|p| named.has(p)) { continue; }
                if strict && !paths.iter().any(|p| named.writes(p)) { continue; }
                let at = std::fs::metadata(&full).ok().filter(|m| m.is_file()).map(|m| crate::util::mtime_ms(&m));
                let theirs = |t: f64| paths.iter().filter_map(|p| self.edits.get(&crate::util::norm_path(p))).flatten().any(|(c, from, to)| c != chat && t >= *from && t <= *to);
                if hits.iter().all(|h| h.0 != *p) && at.is_some_and(|t| t >= run.start && t <= run.end && !theirs(t) && !self.by_other_shell(chat, run, &named, &paths, t)) { hits.push((p.clone(), full)); }
            }
            if !moves.is_empty() { ask.extend(hits.iter().filter(|h| !own.contains(&h.0)).map(|h| (h.0.clone(), Value::Null, true))); }
            let brought = if ask.is_empty() { HashSet::new() } else { self.brought(r, &moves, &ask).unwrap_or_else(|| { failed = true; HashSet::new() }) };
            out.brought.extend(run.files.iter().filter(|f| all.iter().any(|r| ask[..logged].iter().any(|a| brought.contains(&a.0) && same(&in_root(r, &a.0), &f.path)))).map(|f| f.path.clone()));
            out.files.extend(hits.into_iter().filter(|h| !brought.contains(&h.0)).map(|h| ShellFile { path: h.1, created: false, patch: Value::Null }));
        }
        let now = fails(self);
        let looks = looks + (now != seen) as u32;
        run.fails = Some((roots, now, looks));
        if failed && (looks < GIVE_UP || now == before && looks < 3 * GIVE_UP) { return None; }
        // Answered for the repos git may be asked in; the rest of it comes after the user's yes (`ShellRun::waits`), with its tries back.
        if !asks.is_empty() { run.asks = asks; run.part = true; run.fails = None; }
        Some(out)
    }

    /// Has the file list of `root` in `tracked`. False = git didn't answer; an older list can be there.
    fn tracked(&mut self, root: &str) -> bool {
        if self.tracked.get(root).is_none_or(|t| t.0.elapsed().as_secs() >= TRACKED_SECS) {
            let mut t = Tracked::default();
            let Some(list) = self.git(root, &["ls-files", "-z"]) else { return false };
            for p in list.split('\0').filter(|p| !p.is_empty()) { t.by_name.entry(p.rsplit('/').next().unwrap_or(p).to_lowercase()).or_default().push(p.to_string()); }
            t.odd = t.by_name.keys().filter(|n| !n.contains('.') || !n.chars().all(name_char)).cloned().collect();
            self.tracked.insert(root.into(), (std::time::Instant::now(), t));
        }
        true
    }

    /// Has the log of `root` in `made`, up to the end of `run`. None = git didn't answer.
    fn read_log(&mut self, run: &ShellRun, root: &str) -> Option<()> {
        if self.made.get(root).is_some_and(|m| m.read > run.end + 1000.0) { return Some(()); }
        let at = crate::util::now_ms();
        // The reflog is this worktree's own, and still has what was amended or rebased since.
        let log = self.git(root, &["log", "-g", "-n", "1000", "--no-renames", "--no-color", "--no-show-signature", "--name-only", "--date=unix", "--format=%x00%H%x00%h%x00%ct%x00%gd%x00%gs%x00%s"])?;
        let (mut made, mut steps): (Vec<Made>, Vec<Step>) = (vec![], vec![]);
        let mut place: HashMap<String, usize> = HashMap::new();
        for [sha, short, when, entry, how, rest] in records(&log) {
            // (The files stand on lines of their own after the subject.)
            let mut l = rest.lines();
            let subject = l.next().unwrap_or("");
            let Ok(when) = when.parse::<f64>() else { continue };
            // (`HEAD@{1765706400}`: when the entry was written. A commit that is brought in can be old.)
            let at = entry.rsplit_once('{').and_then(|e| e.1.trim_end_matches('}').parse::<f64>().ok()).unwrap_or(0.0) * 1000.0;
            steps.push(Step { sha: sha.into(), at, how: how.into() });
            // (A checkout or reset to a commit is an entry of it too.)
            if let Some(&i) = place.get(sha) { made[i].how.push('\n'); made[i].how.push_str(how); continue; }
            place.insert(sha.into(), made.len());
            made.push(Made { sha: sha.into(), short: short.into(), at: when * 1000.0, how: how.into(), subject: subject.into(), files: l.filter(|l| !l.is_empty()).map(String::from).collect() });
        }
        self.made.insert(root.into(), Log { read: at, made, steps });
        Some(())
    }

    /// Adds the commits `run` made in `root`: made while it ran, with the message in the command, or by its `git revert`, `cherry-pick` or `am`
    /// (`makes`: they write their own). A message that isn't there (`-F file`, `--amend`) counts when it was the only commit made here meanwhile
    /// and the output names it. What `git merge`, `pull` and `rebase` bring in counts for nobody: it is others' work, or the chat's own that counted when it
    /// was committed (a rebase only writes it again; see `merged` for one whose worktree is gone); a conflict's solution shows as the Edit or command that
    /// wrote it. After `read_log`. None = git didn't answer; what is known without it is in `out`. `roots` = the paths of the one repo; the first is what `read_log` had.
    fn commits_of(&mut self, run: &ShellRun, roots: &[String], makes: &[&str], known: &impl Fn(&str) -> Option<HashSet<String>>, out: &mut Found) -> Option<()> {
        let root = roots[0].as_str();
        let meanwhile: Vec<&Made> = self.made[root].made.iter().filter(|m| made_here(m) && meanwhile(run, m.at)).collect();
        let by_itself = |m: &Made| m.how.lines().any(|h| makes.iter().any(|v| verb(h, v)));
        let mut mine: Vec<&Made> = meanwhile.iter().copied().filter(|m| by_itself(m) || says(&run.cmd, &m.subject)).collect();
        if mine.is_empty() && meanwhile.len() == 1 && run.out.contains(&meanwhile[0].short) { mine = meanwhile; }
        let mine: Vec<Made> = mine.into_iter().cloned().collect();
        self.show(run, root, roots, mine, known, out)
    }

    /// What the merges, pulls and rebases in `root` while `run` ran went through. Those right after one another are one (a rebase has an entry for each commit
    /// it picks). After `read_log`.
    fn moves(&self, run: &ShellRun, root: &str) -> Vec<Move> {
        let steps = &self.made[root].steps;
        let is = |s: &Step| meanwhile(run, s.at) && ["merge", "pull", "rebase"].iter().any(|v| verb(&s.how, v));
        let (mut out, mut i) = (vec![], 0);
        while i < steps.len() {
            let n = steps[i..].iter().take_while(|s| is(s)).count();
            if n > 0 { if let Some(from) = steps.get(i + n) { out.push(Move { from: from.sha.clone(), first: steps[i + n - 1].sha.clone(), last: steps[i].sha.clone() }); } }
            i += n + 1;
        }
        out
    }

    /// The commits `run` made itself (with the message in the command) that are only known from its own `moves` in `root`: made in a worktree that it then
    /// removed, whose reflog is gone with it. Not those a rebase wrote again: their first form is in the log of one of `roots`. When the folder can't be known
    /// (`cd $W`, or see `gone_folder`), nor whether the chat's Edits already show there, they aren't listed as commits, and the files they changed count when the command names them.
    fn merged(&mut self, run: &ShellRun, root: &str, roots: &[String], moves: &[Move]) -> Option<Vec<Made>> {
        let there: HashSet<String> = roots.iter().filter_map(|r| self.made.get(r)).flat_map(|l| &l.made).filter(|m| made_here(m) && meanwhile(run, m.at)).map(|m| m.subject.clone()).collect();
        let mut out: Vec<Made> = vec![];
        for m in moves {
            let log = self.git(root, &["log", "-n", "1000", "--no-merges", "--no-renames", "--no-color", "--no-show-signature", "--name-only", "--format=%x00%H%x00%h%x00%ct%x00%s", "--end-of-options", &format!("{}..{}", m.from, m.last), "--"])?;
            for [sha, short, when, rest] in records(&log) {
                let mut l = rest.lines();
                let subject = l.next().unwrap_or("");
                let at = when.parse::<f64>().unwrap_or(0.0) * 1000.0;
                if !meanwhile(run, at) || there.contains(subject) || !says(&run.cmd, subject) || out.iter().any(|m| m.sha == sha) { continue; }
                out.push(Made { sha: sha.into(), short: short.into(), at, how: String::new(), subject: subject.into(), files: l.filter(|l| !l.is_empty()).map(String::from).collect() });
            }
        }
        Some(out)
    }

    /// Which of the files `ask` (path in the repo, the lines the log has, was it last written while the command ran) did the merges `moves` write, and nothing
    /// in the command after them? By the file, when it is still as the merge left it; when it was written since the command, by the log's lines: just those of the
    /// merge. What can't be told is not in it, nor what is past the first `COMMIT_FILES`. None = git didn't answer.
    fn brought(&mut self, root: &str, moves: &[Move], ask: &[(String, Value, bool)]) -> Option<HashSet<String>> {
        let ask = &ask[..ask.len().min(COMMIT_FILES)];
        let spec = |p: &str| format!(":(top,literal){p}");
        let specs: Vec<String> = ask.iter().map(|a| spec(&a.0)).collect();
        let sorted = |patch: &Value| { let mut v: Vec<String> = changed_lines(patch).map(String::from).collect(); v.sort(); v };
        let mut out = HashSet::new();
        // The log has what changed in the end: compared with each merge, and with all of them together (what a rebase wrote twice cancels out).
        if ask.iter().any(|a| !a.2) {
            let mut spans: Vec<(&str, &str)> = moves.iter().map(|m| (m.from.as_str(), m.last.as_str())).collect();
            if let [new, .., old] = moves { spans.push((&old.from, &new.last)); }
            for (a, b) in spans {
                let mut args = vec!["diff", "--no-color", PATCH[0], PATCH[1], NESTED, "--no-renames", "--src-prefix=a/", "--dst-prefix=b/", "-U0", "--end-of-options", a, b, "--"];
                args.extend(specs.iter().map(String::as_str));
                let diff = patches(&self.git(root, &args)?);
                out.extend(ask.iter().filter(|a| !a.2 && diff.get(&a.0).map(|d| sorted(&d.1)).is_some_and(|l| !l.is_empty() && l == sorted(&a.1))).map(|a| a.0.clone()));
            }
        }
        for m in moves {
            // (By its steps: a rebase also writes what is the same in the end.)
            let mut wrote: HashSet<String> = HashSet::new();
            for (a, b) in [(&m.from, &m.first), (&m.first, &m.last)] {
                if a == b { continue; }
                let mut args = vec!["diff", "--name-only", "-z", PATCH[0], PATCH[1], NESTED, "--no-renames", "--end-of-options", a, b, "--"];
                args.extend(specs.iter().map(String::as_str));
                wrote.extend(self.git(root, &args)?.split('\0').filter(|p| !p.is_empty()).map(String::from));
            }
            let look: Vec<&String> = ask.iter().filter(|a| a.2 && wrote.contains(&a.0)).map(|a| &a.0).collect();
            if look.is_empty() { continue; }
            let specs: Vec<String> = look.iter().map(|p| spec(p)).collect();
            let mut args = vec!["diff", "--name-only", "-z", PATCH[0], PATCH[1], NESTED, "--no-renames", "--end-of-options", m.last.as_str(), "--"];
            args.extend(specs.iter().map(String::as_str));
            let since = self.git(root, &args)?;
            out.extend(look.into_iter().filter(|p| !since.split('\0').any(|s| s == p.as_str())).cloned());
        }
        Some(out)
    }

    /// Adds the commits `mine` of the repo `root` to `out`, with those of their lines the chat doesn't show yet. `roots` = the folders their files are named in (of
    /// one repo), the first unless the log line has another.
    fn show(&mut self, run: &ShellRun, root: &str, roots: &[String], mine: Vec<Made>, known: &impl Fn(&str) -> Option<HashSet<String>>, out: &mut Found) -> Option<()> {
        let mut answered = true;
        for m in mine {
            // (As the log line has it, when it does: the file shows once.)
            let full = |f: &str| roots.iter().map(|r| in_root(r, f)).find(|p| run.files.iter().any(|x| same(&x.path, p))).unwrap_or_else(|| in_root(&roots[0], f));
            // None as soon as one of the paths has lines that can't be compared.
            let known = |f: &str| roots.iter().map(|r| known(&in_root(r, f))).collect::<Option<Vec<_>>>().map(|v| v.into_iter().flatten().collect::<HashSet<String>>());
            out.rest.extend(m.files.iter().skip(COMMIT_FILES).map(|f| full(f)));
            let new: Vec<(&String, HashSet<String>)> = m.files.iter().take(COMMIT_FILES).filter_map(|f| Some((f, known(f)?))).collect();
            if new.is_empty() { continue; }
            let specs: Vec<String> = new.iter().map(|(f, _)| format!(":(top,literal){f}")).collect();
            let mut args = vec!["show", "--no-color", PATCH[0], PATCH[1], "--no-renames", "--no-show-signature", "--src-prefix=a/", "--dst-prefix=b/", "--format=", "--end-of-options", &m.sha, "--"];
            args.extend(specs.iter().map(String::as_str));
            let shown = self.git(root, &args);
            answered &= shown.is_some();
            let mut diffs = patches(&shown.unwrap_or_default());
            for (f, mut had) in new {
                let (created, mut patch) = diffs.remove(f).unwrap_or_default();
                // (Committed and amended by one command: the newest comes first and has it all.)
                for l in out.files.iter().filter(|x| same(&x.path, &full(f))).flat_map(|x| x.patch.as_array().into_iter().flatten()).flat_map(|h| h["lines"].as_array().into_iter().flatten()).filter_map(|l| l.as_str()).filter(|l| l.starts_with(['+', '-'])) { had.insert(l.trim_end_matches('\r').to_string()); }
                // Most of its lines are new: a hunk that only touches up what is already shown would count it all twice.
                let fresh = |h: &Value| {
                    let (mut new, mut all) = (0, 0);
                    for l in h["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).filter(|l| l.starts_with(['+', '-']) && !l[1..].trim().is_empty()) { all += 1; new += !had.contains(l.trim_end_matches('\r')) as usize; }
                    new * 2 > all
                };
                // (No hunks: a binary file.)
                match patch.as_array_mut() { Some(h) => { if !had.is_empty() { h.retain(fresh); } if h.is_empty() { continue; } } None => if !had.is_empty() { continue; } }
                out.files.push(ShellFile { path: full(f), created, patch });
            }
        }
        answered.then_some(())
    }
}

/// The folder that is no longer there in which one of `commits` (`Walk::commits`) made the commit `subject`: the top one, which a removed worktree was. It is told
/// by the commit that gives this message; when none does by itself (a heredoc's stands after it), by all whose folder is known. None = that one's folder isn't known, or there are several.
/// (Left: of two removed worktrees the wrong one can be named, when one commit has its message from a heredoc or pipe and the other gives the same text. The file counts all the same.)
fn gone_folder(commits: &[(Option<String>, String)], subject: &str) -> Option<String> {
    let mut of: Vec<_> = commits.iter().filter(|c| says(&c.1, subject)).collect();
    // (Then what has no known folder is passed over: it is no word that this commit was made there.)
    if of.is_empty() { of = commits.iter().filter(|c| c.0.as_ref().is_some_and(|d| Path::new(d).is_absolute())).collect(); }
    let mut out: Option<String> = None;
    for (dir, _) in of {
        let d = Path::new(dir.as_ref()?);
        if d.exists() { continue; }
        // (`/tmp/x` is a path of Git Bash: not known.)
        let top = root_text(d.ancestors().take_while(|a| d.is_absolute() && !a.exists()).last()?);
        if out.as_ref().is_some_and(|o| !same(o, &top)) { return None; }
        out = Some(top);
    }
    out
}

/// Does a command give `subject` as a commit message: a whole line of it (a heredoc's, a `\n` in a string's), or all of a quoted text's first
/// line? Not somewhere inside other text: `fix` is in many a command.
fn says(cmd: &str, subject: &str) -> bool {
    let bare = |s: &str| s.replace(['\\', '`'], "");
    let want = bare(subject);
    if want.trim().is_empty() { return false; }
    let hit = |text: &str| text.match_indices(want.as_str()).any(|(i, _)| {
        let (before, after) = (text[..i].trim_end_matches([' ', '\t']), text[i + want.len()..].trim_start_matches([' ', '\t', '\r']));
        let quote = before.ends_with(['"', '\'']);
        // `-m fix`, `-mfix`, `--message=fix`: no quotes, one word.
        let bare_word = before.rsplit(char::is_whitespace).next().is_some_and(|w| w == "--message=" || w == "--message" || w.starts_with('-') && !w.starts_with("--") && w.ends_with('m'));
        (before.is_empty() || before.ends_with('\n') || quote || bare_word) && (after.is_empty() || after.starts_with(['\n', '"', '\'']) || bare_word && (after.len() < text.len() - i - want.len() || after.starts_with([';', '&', '|', ')'])))
    });
    hit(&bare(cmd)) || hit(&bare(&cmd.replace("\\n", "\n")))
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
    if let Err(why) = crate::git::may_run(Path::new(root)) { return why; }
    // The paths are lower case (`touched`), and git matches a path by exact case unless told otherwise.
    let specs: Vec<String> = paths.iter().map(|p| format!(":(icase,literal){p}")).collect();
    let run = |args: &[&str], specs: &[String]| -> Result<String, String> {
        let mut c = Command::new("git");
        c.current_dir(root).env("GIT_OPTIONAL_LOCKS", "0").env(NO_LAZY_FETCH.0, NO_LAZY_FETCH.1).args(SAFE);
        c.args(args).arg("--").args(specs);
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(crate::util::CREATE_NO_WINDOW); }
        match crate::util::run_timeout(c, None, DIFF_SECS) {
            Some((true, out, _)) => Ok(String::from_utf8_lossy(&out).into_owned()),
            Some((false, _, err)) => Err(format!("git failed: {}", String::from_utf8_lossy(&err).trim())),
            None => Err("git failed: it couldn't be started".into()),
        }
    };
    // Git stays out of the repos inside this one; then the user's own submodules among the paths.
    let mut l = match crate::git::links(Path::new(root)) { Ok(l) => l, Err(e) => return format!("git failed: {e}") };
    l.show_hidden();
    let at = l.at(Path::new(root));
    let asked = |link: &String| { let link = link.to_lowercase(); paths.iter().any(|p| { let p = format!("{at}/{p}").to_lowercase(); let p = p.trim_matches('/'); link == p || link.starts_with(&format!("{p}/")) }) };
    let ours: Vec<String> = l.ours.iter().filter(|p| asked(p)).cloned().collect();
    let mut text = match run(&[CALM[0], CALM[1], "diff", "--no-color", NESTED, PATCH[0], PATCH[1], base], &[&specs[..], &crate::git::but(&l.ours)].concat()) { Ok(t) => t, Err(e) => return e };
    if !ours.is_empty() { match run(&["-c", crate::git::AS_GIT, "diff", "--no-color", PATCH[0], PATCH[1], base], &crate::git::only(&ours)) { Ok(t) => text.push_str(&t), Err(e) => return e } }
    match run(&["ls-files", "--others", "--exclude-standard"], &specs) {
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
    fn over(id: &str, at: &str) -> Value { json!({"type":"queue-operation","operation":"enqueue","timestamp":at,"content":format!("<task-notification>\n<tool-use-id>{id}</tool-use-id>\n<status>completed</status>\n</task-notification>")}) }
    /// An Edit call and its result.
    fn edit(id: &str, path: &str, at: [&str; 2], failed: bool) -> [Value; 2] {
        [json!({"type":"assistant","timestamp":at[0],"message":{"content":[{"type":"tool_use","id":id,"name":"Edit","input":{"file_path":path,"old_string":"a","new_string":"b"}}]}}),
            json!({"type":"user","timestamp":at[1],"message":{"content":[{"type":"tool_result","tool_use_id":id,"content":"x","is_error":failed}]}})]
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
        add_shell_paths(&mut touched, &e.iter().map(|e| e.path.clone()).collect::<Vec<_>>(), "d:/proj");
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
        repos.projects(crate::backend::load_projects().into_iter().map(|p| p.path));
        for f in std::env::var("CHATS").unwrap_or_default().split(';').filter(|f| !f.is_empty()) {
            let mut p = crate::code::Parser::default();
            p.feed_jsonl(&std::fs::read_to_string(f).unwrap());
            let logged = crate::code::files(&p.edits).len();
            let before = p.edits.clone();
            let t = std::time::Instant::now();
            p.look("me", &mut repos, LONG);
            println!("{f}: {logged} files from the log, {} with disk and git ({} ms)", crate::code::files(&p.edits).len(), t.elapsed().as_millis());
            // (What the log listed and a merge had written.)
            for x in before.iter().filter(|x| !p.edits.iter().any(|e| e.tool_id == x.tool_id && e.path == x.path)) { println!("  taken away: {} {:?} of {}", x.path, x.counts(), x.tool_id); }
            for x in crate::code::files(&p.edits) { println!("  {} +{} -{} ({} edits)", x.path, x.added, x.removed, x.edits.len()); }
        }
    }

    #[test]
    fn a_command_names_a_file() {
        let p = "F:\\My Game\\src\\Back\\mod.rs";
        let names = |cmd: &str, path: &str| Named::new(cmd, "F:\\My Game", false).has(path);
        for t in ["sed -i s/a/b/ src/back/mod.rs", "f = 'F:\\\\My Game\\\\src\\\\back\\\\mod.rs'", "\"/f/My Game/src/Back/mod.rs\"", "cd src/ui; x ../back/mod.rs", "cd src/back && x mod.rs.", "x $D/mod.rs", "x \"${D}/mod.rs\"", "x \"$(pwd)/mod.rs\"", "cd src/back/sub; x ../mod.rs", "x ./src/back/mod.rs",
            "cd src/ui; cd ../back; x mod.rs", "for f in ('mod.rs', 'b.rs'): fix('src/back/' + f)", "sed -i s/a/b/ src/*/mod.rs", "sed -i s/a/b/ src/back/*.rs", "cd src && rm {back,ui}/mod.rs", "cd $R/src/back && x mod.rs", "git -C \"$R\" checkout mod.rs 2>/dev/null"] { assert!(names(t, p), "{t}"); }
        for t in ["x src/ui/mod.rs", "x my-mod.rs", "x mod.rs.bak", "x mod.rsx", "x other/back/mod.rs", "x feedback/mod.rs", "cargo build",
            "x mod.rs", "cd src/ui; x mod.rs", "x ../mod.rs", "x src/back.rs mod.rs", "grep x src/back/*.rs", "sed -i s/a/b/ src/*.rs",
            "cd src/ui && fix mod.rs && cd - && cargo test", "x mod.rs; cd $R && cargo test", "(cd $R; ls); x mod.rs", "git -C $R log; x mod.rs", "git -C $R checkout other.rs 2>/dev/null; x mod.rs"] { assert!(!names(t, p), "{t}"); }
        assert!(!names("cargo build", "F:\\My Game\\build") && names("x out/build", "F:\\My Game\\out\\build"));
        assert!(names("open('build', 'w')", "F:\\My Game\\build") && names("echo x >> build", "F:\\My Game\\build") && names("fix Makefile", "F:\\My Game\\Makefile"));
        for t in ["x 'docs/my notes+[1].md'", "x docs/my\\ notes+\\[1\\].md", "x 'docs\\my notes+[1].md'"] { assert!(names(t, "F:\\My Game\\docs\\My Notes+[1].md"), "{t}"); }
    }

    #[test]
    fn a_command_wrote_a_file_by_its_text() {
        let by = |cmd: &str, cwd: &str| wrote_by_text(cmd, cwd, false, "C:\\made-up\\src\\a.rs");
        for c in ["sed -i 's/x/y/' src/a.rs && cargo test", "sed -i s/x/y/ src/*.rs", "cd src; echo x > a.rs", "mv b.rs /c/made-up/src/a.rs", "python - <<'E'\np='src/a.rs'\nopen(p,'w').write('x')\nE", "cd $X && python fix.py src/a.rs"] { assert!(by(c, "C:\\made-up"), "{c}"); }
        for c in ["cat src/a.rs", "grep x src/a.rs > out.txt", "python fix.py", "sed -i s/x/y/ src/b.rs", "python fix.py other/a.rs"] { assert!(!by(c, "C:\\made-up"), "{c}"); }
        // Another repo has a file of that name too.
        assert!(!by("python fix.py src/a.rs", "C:\\made-up-too") && !by("sed -i s/x/y/ src/a.rs", "C:\\made-up-too"));
        assert!(by("python fix.py C:/made-up/src/a.rs", "C:\\made-up-too") && by("python fix.py /c/made-up/src/a.rs", "C:\\made-up-too"));
    }

    #[test]
    fn a_command_runs_a_script_or_writes() {
        let w = |c: &str| command_walk(c, "F:/G", false);
        for c in ["python fix.py a.rs", "cd src && nice -n 19 python3 fix.py", "timeout 60 ./fix.sh a.rs", "C:/Py/python.exe x", "env A=1 node x.js", "nohup bash go", "python fix.py test_a.py", "python update_tests.py a.py", "npx eslint --fix a.js", "python fix.py --runner pytest a.py", "npx jest -u a.js", "python \"$D/fix.py\" pytest", "./fix.sh mypy a.py", "python fix.py pytest", "uv run fix.py pytest", "pytest.py --snapshot-update a.py", "env -u X python fix.py", "uv run"] { assert!(w(c).script, "{c}"); }
        for c in ["cargo test a.rs", "grep python a.rs", "sed -i s/a/b/ fix.py", "nice -n 19 cargo test x.py", "git add fix.py", "nice -n 19 python -m pytest a.py", "npx vitest a.js", "node node_modules/jest/bin/jest.js a.js", "python .venv/Scripts/pytest.exe a.py", "python -m mypy a.py",
            "python -u -m pytest a.py", "env -u X python -m pytest a.py", "uv run pytest a.py", "uv run --with x python -m pytest a.py", "bun run vitest a.js", "python -W ignore -m pytest a.py", "python -m coverage run -m pytest a.py"] { assert!(!w(c).script, "{c}"); }
        let writes = |c: &str| Named::new(c, "F:\\G", false).writes("F:\\G\\src\\a.rs");
        for c in ["gen > src/a.rs", "cd src; gen 2>&1 >>a.rs", "rm src/a.rs", "cd $R && sed -i s/a/b/ ./src/a.rs", "cd $R/src; mv x a.rs", "cd $R && gen > src/a.rs"] { assert!(writes(c), "{c}"); }
        for c in ["cat < src/a.rs", "test src/a.rs", "cd $R && sed -i s/a/b/ other/a.rs", "cd $R && sed -i s/a/b/ *.rs", "gen > a.rs", "cd $R && rm da.rs"] { assert!(!writes(c), "{c}"); }
    }

    #[test]
    fn a_command_gives_a_message() {
        for (c, s) in [("git commit -m \"fix\"", "fix"), ("git commit -qm 'fix' && git push", "fix"), ("git commit -m fix; ls", "fix"), ("git commit --message=fix", "fix"), ("git commit -m \"feat: \\\"both\\\" files\"", "feat: \"both\" files"),
            ("git commit -m \"$(cat <<'EOF'\nfix: `x`\n\nbody\nEOF\n)\"", "fix: `x`"), ("printf 'fix: a\\n\\nbody' | git commit -F -", "fix: a"), ("git commit -m 'fix: a\nbody'", "fix: a"), ("git commit -m 'fix: src\\new.rs'", "fix: src\\new.rs")] { assert!(says(c, s), "{c}"); }
        for c in ["git commit -m 'fix: the save'", "git commit -m 'docs: fix'", "python fix.py && git commit -m docs", "git commit -m 'docs: y\n\nfix the rest'", "./fix; git commit -F msg", "git commit -m \"fix the 'save' button\""] { assert!(!says(c, "fix"), "{c}"); }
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
        let git = |a: &[&str], date: &str| { let o = Command::new("git").current_dir(&dir).env("GIT_AUTHOR_DATE", date).env("GIT_COMMITTER_DATE", date).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "core.hooksPath=none", "-c", "maintenance.auto=false"]).args(a).output().unwrap(); assert!(o.status.success(), "{a:?} {}", String::from_utf8_lossy(&o.stderr)); };
        let put = |f: &str, t: &str, at: &str| { let p = dir.join(f); std::fs::write(&p, t).unwrap(); let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(crate::util::parse_iso(at).unwrap() as u64); std::fs::File::options().write(true).open(&p).unwrap().set_modified(at).unwrap(); };
        let t = |m: u32| format!("2026-12-14T10:{m:02}:00Z");
        for f in ["src/A.rs", "src/b.rs", "src/late.rs", "c.md"] { put(f, "one\n", &t(0)); }
        git(&["init", "-q"], &t(0)); git(&["add", "."], &t(0)); git(&["commit", "-qm", "start"], &t(0));

        let mut repos = asks(&root);
        let mut p = crate::code::Parser::default();
        let feed = |p: &mut crate::code::Parser, l: [Value; 2]| for e in &l { p.feed(e); };
        // Written during the command: A.rs. After it: late.rs. Not named: c.md. Not written: b.rs.
        put("src/A.rs", "two\n", &t(2)); put("src/late.rs", "two\n", &t(5)); put("c.md", "two\n", &t(2));
        feed(&mut p, bash("t1", &root, "cd src; python - <<'E'\nfor f in ('a.rs', 'b.rs', 'late.rs', 'none.rs'): fix(f)\nE", [&t(1), &t(3)], "", Value::Null));
        assert!(p.edits.is_empty());
        assert!(p.look("me", &mut repos, LONG));
        let seen = |p: &crate::code::Parser| p.edits.iter().map(|e| (e.tool_id.clone(), crate::code::short_path(&e.path, &root), e.counts())).collect::<Vec<_>>();
        let named = ("t1".to_string(), "src/A.rs".to_string(), (0, 0));
        assert_eq!(seen(&p), [named.clone()]);
        assert!(!p.look("me", &mut repos, LONG), "each command is looked at once");

        // Its own commit (the message in a heredoc) brings the lines; another chat's, made while this command ran, is not its.
        git(&["commit", "-qm", "feat: \"both\" files", "--", "src/A.rs", "src/late.rs"], &t(7));
        put("src/b.rs", "two\n", &t(8)); git(&["commit", "-qm", "fix: not ours", "--", "src/b.rs"], &t(8));
        feed(&mut p, bash("t2", &root, "cargo test && git commit -qm \"feat: \\\"both\\\" files\" -- src", [&t(6), &t(9)], "", Value::Null));
        assert!(p.look("me", &mut repos, LONG));
        assert_eq!(seen(&p), [named, ("t2".into(), "src/A.rs".into(), (1, 1)), ("t2".into(), "src/late.rs".into(), (1, 1))]);
        // A message that isn't in the command: the only commit made meanwhile, named in the output. Files with lines of their own aren't counted twice.
        put("c.md", "three\n", &t(11)); put("src/A.rs", "three\n", &t(11)); git(&["commit", "-qam", "docs: from a file"], &t(12));
        let sha = git_out(&root, &["rev-parse", "--short", "HEAD"]).unwrap();
        feed(&mut p, bash("t3", &root, "git commit -qaF msg.txt; git log --oneline -1", [&t(11), &t(13)], &format!("{} docs: from a file", sha.trim()), Value::Null));
        let mut repos = asks(&root); // (commits are read once per moment, and these are dated back)
        assert!(p.look("me", &mut repos, LONG));
        assert_eq!(seen(&p)[3..], [("t3".into(), "c.md".into(), (1, 1)), ("t3".into(), "src/A.rs".into(), (1, 1))], "A.rs changed again");
        // What the chat already shows isn't counted again: here all of a new file but one line touched up since.
        put("new.md", "a\nb\nc\nd\n", &t(21)); git(&["add", "new.md"], &t(21)); git(&["commit", "-qm", "docs: new"], &t(21));
        let mut repos = asks(&root);
        feed(&mut p, bash("t5", &root, "cat > new.md", [&t(19), &t(20)], "", json!({"files":[{"filePath":format!("{root}\\new.md"),"created":true,"hunks":[{"oldStart":0,"newStart":1,"lines":["+a","+b","+c","+e"]}]}]})));
        feed(&mut p, bash("t6", &root, "git commit -qm 'docs: new'", [&t(21), &t(22)], "", Value::Null));
        p.look("me", &mut repos, LONG);
        assert_eq!(seen(&p)[5..], [("t5".into(), "new.md".into(), (4, 0))]);
        feed(&mut p, bash("t4", &root, "git commit -qaF msg.txt", [&t(11), &t(13)], "", Value::Null));
        assert!(!p.look("me", &mut repos, LONG), "no word of whose commit it was");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `Repos` with one listed project.
    fn asks(project: &str) -> Repos { let mut r = Repos::default(); r.projects([project.to_string()]); r }

    /// A repo in the temp folder with one commit at 10:00, for the two tests below.
    struct Repo { dir: std::path::PathBuf, root: String }
    impl Repo {
        fn new(tag: &str, files: &[&str]) -> Repo {
            let dir = std::env::temp_dir().join(format!("catz-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let r = Repo { root: dir.to_string_lossy().into_owned(), dir };
            for f in files { r.put(f, "one\n", 0); }
            r.git(&["init", "-q"], 0); r.git(&["add", "."], 0); r.git(&["commit", "-qm", "start"], 0);
            r
        }
        fn at(m: u32) -> String { format!("2026-12-14T10:{m:02}:00Z") }
        fn git(&self, a: &[&str], m: u32) {
            let o = Command::new("git").current_dir(&self.dir).env("GIT_AUTHOR_DATE", Self::at(m)).env("GIT_COMMITTER_DATE", Self::at(m)).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", "-c", "core.hooksPath=none", "-c", "maintenance.auto=false"]).args(a).output().unwrap();
            assert!(o.status.success(), "{a:?} {}", String::from_utf8_lossy(&o.stderr));
        }
        fn put(&self, f: &str, t: &str, m: u32) {
            let p = self.dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, t).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(crate::util::parse_iso(&Self::at(m)).unwrap() as u64);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(at).unwrap();
        }
        fn run(&self, p: &mut crate::code::Parser, id: &str, cmd: &str, from: u32, to: u32) { for e in bash(id, &self.root, cmd, [&Self::at(from), &Self::at(to)], "", Value::Null) { p.feed(&e); } }
        /// A command that goes to the background at once, and the word that it is over.
        fn launch(&self, p: &mut crate::code::Parser, id: &str, cmd: &str, m: u32) { let mut l = bash(id, &self.root, cmd, [&Self::at(m), &Self::at(m)], "", Value::Null); l[1]["toolUseResult"]["backgroundTaskId"] = json!("b1"); for e in &l { p.feed(e); } }
        fn over(p: &mut crate::code::Parser, id: &str, m: u32) { p.feed(&over(id, &Self::at(m))); }
        /// The files the call `id` shows.
        fn of(&self, p: &crate::code::Parser, id: &str) -> Vec<String> { let mut v: Vec<_> = p.edits.iter().filter(|e| e.tool_id == id).map(|e| crate::code::short_path(&e.path, &self.root)).collect(); v.sort(); v }
    }
    impl Drop for Repo { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

    #[test]
    fn git_that_fails_is_asked_again() {
        let r = Repo::new("shell-retry", &["a.rs"]);
        r.put("a.rs", "two\n", 2); r.git(&["commit", "-qam", "fix: a"], 3);
        let mut repos = Repos { broken: Some(GitFail::Failed), retry: std::time::Duration::ZERO, ..asks(&r.root) };
        let mut p = crate::code::Parser::default();
        r.run(&mut p, "t1", "fix a.rs; git commit -qam 'fix: a'", 1, 4);
        assert!(!p.look("me", &mut repos, LONG), "no answer: it waits");
        repos.broken = None;
        assert!(p.look("me", &mut repos, LONG));
        assert_eq!(r.of(&p, "t1"), ["a.rs"]);
        // A git that never answers holds a command only for a few failures; one that just failed isn't asked at once.
        let mut repos = Repos { broken: Some(GitFail::Failed), ..asks(&r.root) };
        r.run(&mut p, "t2", "git commit -qam 'fix: a'", 1, 4);
        for _ in 0..9 { p.look("me", &mut repos, LONG); }
        assert_eq!(repos.fails.values().map(|f| f.0).collect::<Vec<_>>(), [1, 1], "the log and the file list, once each");
        repos.retry = std::time::Duration::ZERO;
        for _ in 0..3 { p.look("me", &mut repos, LONG); }
        repos.broken = None;
        assert!(!p.look("me", &mut repos, LONG) && r.of(&p, "t2").is_empty(), "given up");
        // Only the log fails: what the disk shows is still found at the end.
        r.run(&mut p, "t3", "fix a.rs; git commit -qF msg", 1, 4);
        let mut repos = Repos { retry: std::time::Duration::ZERO, ..asks(&r.root) };
        std::fs::rename(r.dir.join(".git/logs"), r.dir.join(".git/logs-off")).unwrap();
        std::fs::write(r.dir.join(".git/HEAD"), "ref: refs/heads/none\n").unwrap();
        for _ in 0..GIVE_UP { p.look("me", &mut repos, LONG); }
        assert_eq!(r.of(&p, "t3"), ["a.rs"]);
    }

    #[test]
    fn a_strangers_repo_starts_no_program() {
        // Somebody's unpacked repo inside a listed project; the chat's command went there.
        let r = Repo::new("shell-trap", &["a.rs"]);
        let inner = Repo { dir: r.dir.join("got/it"), root: format!("{}\\got\\it", r.root) };
        inner.put("b.rs", "one\n", 0); inner.git(&["init", "-q"], 0); inner.git(&["add", "."], 0); inner.git(&["commit", "-qm", "start"], 0);
        inner.put("b.rs", "two\n", 2); inner.git(&["commit", "-qam", "fix: b"], 2);
        let ran = crate::git::booby_trap(&inner.dir);
        let took = || { let t = std::fs::read_to_string(&ran).unwrap_or_default(); let _ = std::fs::remove_file(&ran); t };
        inner.git(&["ls-files", "-z"], 0); assert!(took().contains("fsmonitor"), "plain git walks into the trap");
        inner.git(&["show", "HEAD"], 0); assert!(took().contains("textconv"));
        let mut p = crate::code::Parser::default();
        r.run(&mut p, "t1", "cd got/it && sed -i s/one/two/ b.rs && git commit -qam 'fix: b'", 1, 3);
        let mut repos = asks(&r.root);
        assert!(!p.look("me", &mut repos, LONG) && p.edits.is_empty(), "git isn't asked there");
        assert!(repos.fails.is_empty() && repos.tracked.keys().all(|k| same(k, &r.root)) && repos.made.keys().all(|k| same(k, &r.root)));
        assert_eq!(took(), "");
        // Listed as a project: asked, and still none of its programs runs.
        r.run(&mut p, "t2", "cd got/it && sed -i s/one/two/ b.rs && git commit -qam 'fix: b'", 1, 3);
        assert!(p.look("me", &mut asks(&inner.root), LONG));
        assert_eq!((r.of(&p, "t2"), p.edits[0].counts()), (vec!["got/it/b.rs".to_string()], (1, 1)));
        assert!(diff(&inner.root, "HEAD~1", &["b.rs".into()]).contains("+two"));
        assert_eq!(took(), "");
        crate::git::lose_blob(&inner.dir, "b.rs");
        assert!(git_out(&inner.root, &["show", PATCH[0], PATCH[1], "HEAD"]).is_err());
        assert_eq!(took(), "");
    }

    #[test]
    fn a_diff_stays_out_of_a_nested_repo() {
        let r = Repo::new("diff-nested", &["a.rs"]);
        let ran = crate::git::nested_trap(&r.dir, "got");
        crate::git::list_nested(&r.dir, "got");
        r.put("a.rs", "two\n", 2);
        crate::git::took(&ran);
        r.git(&["diff", "HEAD"], 3); assert!(crate::git::took(&ran).contains("clean"), "plain git walks into the trap");
        assert!(diff(&r.root, "HEAD", &["a.rs".into(), "got".into()]).contains("+two"));
        assert_eq!(crate::git::took(&ran), "");
    }

    #[test]
    fn a_projects_worktrees_are_asked_too() {
        let r = Repo::new("shell-trees", &["a.rs", "sub/b.rs"]);
        let (one, two) = (format!("{}/.worktrees/one", r.root), format!("{}/.worktrees/two", r.root));
        r.git(&["worktree", "add", "-q", "-b", "one", &one], 1); r.git(&["-c", "worktree.useRelativePaths=true", "worktree", "add", "-q", "-b", "two", &two], 1);
        let mut repos = asks(&format!("{}\\sub", r.root));
        assert!([&r.root, &one, &two].into_iter().all(|d| repos.is_ours(&repo_root(d).unwrap())), "of a project that is a folder in the repo");
        assert!(asks(&one).is_ours(&two) && asks(&one).is_ours(&r.root) && !Repos::default().is_ours(&r.root));
        assert!(!repos.is_ours(&format!("{}/sub", r.root)));
        #[cfg(windows)] {
            let link = format!("{}-link", r.root);
            let _ = std::fs::remove_dir(&link);
            assert!(Command::new("cmd").args(["/c", "mklink", "/J", &link, &r.root]).output().unwrap().status.success());
            let mut by_link = asks(&link);
            let ours = [link.clone(), format!("{link}/.worktrees/one"), two.clone()].iter().all(|d| by_link.is_ours(d));
            std::fs::remove_dir(&link).unwrap();
            assert!(ours, "listed through a junction");
        }
        // Another repo where a worktree was.
        std::fs::remove_dir_all(&one).unwrap(); std::fs::create_dir_all(format!("{one}/.git")).unwrap();
        repos.projects([r.root.clone()]);
        assert!(!repos.is_ours(&one) && repos.is_ours(&two));
    }

    /// One repo, reached by two paths in a command: its files show once, under the path of the folder the command started in.
    #[cfg(windows)]
    #[test]
    fn a_repo_by_two_paths_is_one_repo() {
        let r = Repo::new("shell-twice", &["a.rs", "b.rs", "c.rs"]);
        let link = format!("{}-link", r.root);
        let _ = std::fs::remove_dir(&link);
        assert!(Command::new("cmd").args(["/c", "mklink", "/J", &link, &r.root]).output().unwrap().status.success());
        r.put("a.rs", "two\n", 2); r.git(&["commit", "-qam", "fix: a"], 3);
        r.put("b.rs", "two\n", 5); r.put("c.rs", "two\n", 5); r.git(&["commit", "-qam", "fix: b"], 6);
        r.put("c.rs", "three\n", 8);
        let real = r.root.replace('\\', "/");
        let mut p = crate::code::Parser::default();
        for (id, cmd, from, to) in [("t1", format!("cd {real} && git commit -qam 'fix: a'"), 1, 4), ("t2", format!("sed -i s/one/two/ {real}/b.rs; cd {real}; git commit -qam 'fix: b'"), 5, 7), ("t3", format!("cd {real} && fix {real}/c.rs"), 8, 9)] {
            for e in bash(id, &link, &cmd, [&Repo::at(from), &Repo::at(to)], "", Value::Null) { p.feed(&e); }
        }
        p.look("me", &mut asks(&link), LONG);
        let shown = |id: &str| { let mut v: Vec<String> = p.edits.iter().filter(|e| e.tool_id == id).map(|e| e.path.replace(&link, "LINK").replace('/', "\\").replace(&r.root, "REAL")).collect(); v.sort(); v };
        let got = [shown("t1"), shown("t2"), shown("t3")];
        // Listed by the other path: that one is the project's.
        let mut q = crate::code::Parser::default();
        for e in bash("t4", &link, &format!("cd {real} && git commit -qam 'fix: a'"), [&Repo::at(1), &Repo::at(4)], "", Value::Null) { q.feed(&e); }
        q.look("me", &mut asks(&r.root), LONG);
        let listed: Vec<String> = q.edits.iter().map(|e| e.path.clone()).collect();
        // The chat's own Edit by the other path, while the command ran: not the command's.
        let mut o = crate::code::Parser::default();
        let c = format!("{}\\c.rs", r.root);
        for e in bash("t5", &link, &format!("fix {real}/c.rs"), [&Repo::at(7), &Repo::at(9)], "", Value::Null).into_iter().chain(edit("e1", &c, [&Repo::at(7), &Repo::at(8)], false)) { o.feed(&e); }
        let mut repos = asks(&link);
        repos.edits(o.written().map(|(f, a, b)| ("me", f, a, b)).collect::<Vec<_>>());
        o.look("me", &mut repos, LONG);
        let own: Vec<String> = o.edits.iter().map(|e| e.path.clone()).collect();
        // An Edit from before the command says nothing about its files.
        for e in bash("t6", &link, &format!("cd {real} && fix {real}/c.rs"), [&Repo::at(8), &Repo::at(9)], "", Value::Null) { o.feed(&e); }
        repos.edits([("me", c.as_str(), crate::util::parse_iso(&Repo::at(1)).unwrap(), crate::util::parse_iso(&Repo::at(2)).unwrap())]);
        o.look("me", &mut repos, LONG);
        let later: Vec<String> = o.edits.iter().filter(|e| e.tool_id == "t6").map(|e| e.path.clone()).collect();
        std::fs::remove_dir(&link).unwrap();
        assert_eq!(own, [c]);
        assert_eq!(later, [format!("{link}\\c.rs")]);
        assert_eq!(listed, [format!("{}\\a.rs", r.root)]);
        assert_eq!(got[0], ["LINK\\a.rs"]);
        assert_eq!(got[1].iter().filter(|f| f.ends_with("b.rs")).count(), 1, "{:?}", got[1]);
        assert_eq!(got[1].iter().filter(|f| f.ends_with("c.rs")).count(), 1, "{:?}", got[1]);
        assert_eq!(got[2], ["LINK\\c.rs"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_repo_at_the_top_of_a_drive() {
        // (`F:` alone is the folder the app is in on that drive.)
        assert_eq!(["f:\\", "f:/", "f:\\x", "F:/x/", "\\\\host\\share\\x"].map(|p| root_text(Path::new(p))), ["F:/", "F:/", "F:/x", "F:/x", "//host/share/x"]);
        let here = std::env::current_dir().unwrap().to_string_lossy()[..2].to_string();
        assert_eq!(repo_root(&here), repo_root(&format!("{here}/")), "not the repo these tests run in");
        assert_eq!((in_root("F:/", "a/b.rs"), in_root("F:/x", "a/b.rs")), ("F:\\a\\b.rs".to_string(), "F:\\x\\a\\b.rs".to_string()));
    }

    #[test]
    fn odd_names_patterns_reverts_and_background_commands() {
        let odd = ["Makefile", "docs/My Notes+[1].md", "src/ui/a.rs", "src/ui/b.rs", "src/a.rs"];
        let r = Repo::new("shell-odd", &odd);
        let (mut repos, mut p) = (asks(&r.root), crate::code::Parser::default());
        for f in odd { r.put(f, "two\n", 2); }
        r.run(&mut p, "t1", "python fix.py Makefile 'docs/My Notes+[1].md'", 1, 3);
        r.run(&mut p, "t2", "sed -i s/one/two/ src/ui/*.rs", 1, 3);
        p.look("me", &mut repos, LONG);
        assert_eq!((r.of(&p, "t1"), r.of(&p, "t2")), (vec!["Makefile".to_string(), "docs/My Notes+[1].md".into()], vec!["src/ui/a.rs".to_string(), "src/ui/b.rs".into()]));

        // `git revert` and `cherry-pick` write their own message; another chat's commit meanwhile has none of theirs.
        r.git(&["commit", "-qam", "all two"], 4); r.git(&["revert", "--no-edit", "HEAD"], 6);
        r.put("src/a.rs", "other\n", 6); r.git(&["commit", "-qam", "fix"], 6);
        r.run(&mut p, "t3", "git revert --no-edit HEAD # fix", 5, 7);
        p.look("me", &mut asks(&r.root), LONG);
        assert_eq!(r.of(&p, "t3").len(), odd.len());
        assert!(!p.edits.iter().any(|e| e.tool_id == "t3" && e.hunks.iter().flat_map(|h| &h.lines).any(|l| l == "+other")));
        r.git(&["checkout", "-q", "-b", "side", "HEAD~3"], 7); r.git(&["cherry-pick", "HEAD@{1}"], 8);
        r.run(&mut p, "t4", "git cherry-pick main", 8, 9);
        p.look("me", &mut asks(&r.root), LONG);
        assert_eq!(r.of(&p, "t4"), ["src/a.rs"]);

        // A background command is looked at when it is over: its result comes as it starts. A stopped one (a server) isn't.
        let launch = |p: &mut crate::code::Parser, id: &str, cmd: &str| { let mut l = bash(id, &r.root, cmd, [&Repo::at(10), &Repo::at(10)], "", Value::Null); l[1]["toolUseResult"]["backgroundTaskId"] = json!("b1"); for e in &l { p.feed(e); } };
        let note = |id: &str, status: &str| json!({"type":"queue-operation","operation":"enqueue","timestamp":Repo::at(20),"content":format!("<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>{id}</tool-use-id>\n<status>{status}</status>\n</task-notification>")}).to_string();
        r.put("src/ui/b.rs", "at once\n", 10);
        launch(&mut p, "t6", "sed -i s/a/b/ src/ui/a.rs src/ui/b.rs; serve");
        assert!(p.look("me", &mut asks(&r.root), LONG));
        assert_eq!(r.of(&p, "t6"), ["src/ui/b.rs"], "changed before it went to the background");
        launch(&mut p, "t5", "sleep 9; sed -i s/a/b/ src/a.rs"); launch(&mut p, "t7", "test src/a.rs");
        r.put("src/a.rs", "late\n", 15); r.put("src/ui/a.rs", "late\n", 15);
        assert!(!p.look("me", &mut asks(&r.root), LONG));
        let two = note("t5", "completed").replace("</task-notification>", &format!("</task-notification>{}", "\\n<task-notification>\\n<tool-use-id>t7</tool-use-id><status>completed</status></task-notification>"));
        for l in [two.clone(), two, note("t6", "killed")] { p.feed_jsonl(&l); }
        assert!(p.look("me", &mut asks(&r.root), LONG));
        assert_eq!((r.of(&p, "t5"), r.of(&p, "t6")), (vec!["src/a.rs".to_string()], vec!["src/ui/b.rs".to_string()]), "stopped: not looked at again");
        assert!(r.of(&p, "t7").is_empty(), "a test only names the file, and it ran for long");
    }

    /// What came in from another branch is nobody's here; `git am` commits count, and one command's commit and its amend count once.
    #[test]
    fn merges_and_rebases_count_for_nobody() {
        let r = Repo::new("shell-merge", &["a.rs", "b.rs", "c.rs"]);
        let mut p = crate::code::Parser::default();
        r.git(&["branch", "-M", "main"], 0);
        // Committed by another chat on its branch while the merge's command ran.
        r.git(&["worktree", "add", "-q", "-b", "side", "tree"], 1);
        let tree = Repo { dir: r.dir.join("tree"), root: format!("{}\\tree", r.root) };
        tree.put("a.rs", "side\n", 6); tree.git(&["commit", "-qam", "fix: side"], 6);
        r.git(&["merge", "-q", "side"], 7);
        let sha = git_out(&r.root, &["rev-parse", "--short", "HEAD"]).unwrap();
        let line = |id: &str, cmd: &str, from: u32, to: u32| bash(id, &r.root, cmd, [&Repo::at(from), &Repo::at(to)], sha.trim(), Value::Null);
        for e in line("ff", "git merge side # the commit 'fix: side'", 5, 8) { p.feed(&e); }
        p.look("me", &mut asks(&r.root), LONG);
        assert!(r.of(&p, "ff").is_empty(), "{:?}", r.of(&p, "ff"));
        // Committed in a worktree and merged by one command.
        r.git(&["worktree", "add", "-q", "-b", "gone", "gone"], 8);
        let gone = Repo { dir: r.dir.join("gone"), root: format!("{}\\gone", r.root) };
        gone.put("b.rs", "gone\n", 9); gone.git(&["commit", "-qam", "fix: gone"], 9);
        r.git(&["merge", "-q", "--ff-only", "gone"], 9);
        let cmd = "cd gone && git commit -qam 'fix: gone' && cd .. && git merge --ff-only gone";
        r.run(&mut p, "both-there", cmd, 8, 10);
        p.look("me", &mut asks(&r.root), LONG);
        assert_eq!(r.of(&p, "both-there"), ["gone/b.rs"], "once, where it was made");
        // A merge commit of its own, and a rebase that writes a commit again.
        r.git(&["checkout", "-q", "-b", "two"], 10); r.put("b.rs", "two\n", 10); r.git(&["commit", "-qam", "feat: two"], 10);
        r.git(&["checkout", "-q", "main"], 11); r.put("c.rs", "main\n", 11); r.git(&["commit", "-qam", "feat: main"], 11);
        r.git(&["merge", "-q", "--no-ff", "-m", "merge two", "two"], 13);
        r.run(&mut p, "no-ff", "git merge --no-ff -m 'merge two' two", 12, 14);
        r.git(&["checkout", "-q", "two"], 15); r.git(&["rebase", "-q", "main~1"], 16);
        r.run(&mut p, "rebase", "git rebase main~1 # 'feat: two'\n# commit", 16, 17);
        p.look("me", &mut asks(&r.root), LONG);
        assert!(r.of(&p, "no-ff").is_empty() && r.of(&p, "rebase").is_empty());
        // `git am` writes the patch's own message.
        r.git(&["checkout", "-q", "main"], 20); r.put("c.rs", "patched\n", 20); r.git(&["commit", "-qam", "fix: by mail"], 20);
        r.git(&["format-patch", "-1", "-o", "out"], 20); r.git(&["reset", "-q", "--hard", "HEAD~1"], 21);
        let mail = std::fs::read_dir(r.dir.join("out")).unwrap().next().unwrap().unwrap().path();
        r.git(&["am", "-q", &mail.to_string_lossy()], 23);
        r.run(&mut p, "am", "git am out/*.patch", 22, 24);
        r.put("b.rs", "x\n", 26); r.git(&["commit", "-qam", "fix: twice"], 26); r.git(&["commit", "-q", "--amend", "--no-edit", "--reset-author"], 27);
        r.run(&mut p, "amend", "git commit -qam 'fix: twice'; git commit -q --amend --no-edit", 25, 28);
        p.look("me", &mut asks(&r.root), LONG);
        assert_eq!((r.of(&p, "am"), r.of(&p, "amend")), (vec!["c.rs".to_string()], vec!["b.rs".to_string()]));
    }

    /// The subject of a commit that a merge brought in holds a whole record of the reflog, with an option as its id. Git once got that as an argument.
    #[test]
    fn a_message_gives_git_no_option() {
        let at = (crate::util::parse_iso(&Repo::at(5)).unwrap() / 1000.0) as u64;
        let mut wrote = vec![];
        // `brought`, `merged` and `show`. (`how` = what the made-up entry says: one of a commit counts as the command's own, and `brought` isn't asked.)
        for (id, how, cmd) in [("brought", "x", "git pull; test a.rs"), ("merged", "x", "git pull; git commit -m 'fix: b'"), ("show", "commit: x", "git commit -m 'fix: a'")] {
            let r = Repo::new(&format!("shell-forged-{id}"), &["a.rs"]);
            r.git(&["branch", "-M", "main"], 0); r.git(&["checkout", "-q", "-b", "side"], 1);
            r.put("a.rs", "side\n", 1);
            r.git(&["commit", "-qam", &format!("Fix typo\x1e--output=kept.txt\x1f{at}\x1fHEAD@{{{at}}}\x1f{how}\x1ffix: a")], 1);
            r.git(&["checkout", "-q", "main"], 2); r.git(&["merge", "-q", "side"], 5);
            r.put("a.rs", "side\n", 5); r.put("kept.txt", "mine\n", 0);
            let there = || { let mut v: Vec<_> = std::fs::read_dir(&r.dir).unwrap().map(|e| { let e = e.unwrap(); (e.file_name(), std::fs::read(e.path()).unwrap_or_default()) }).collect(); v.sort(); v };
            let before = there();
            let (mut p, mut repos) = (crate::code::Parser::default(), asks(&r.root));
            r.run(&mut p, id, cmd, 4, 7);
            p.look("me", &mut repos, LONG);
            if there() != before { wrote.push(id); } else { assert!(p.edits.is_empty() && repos.fails.is_empty(), "{id}"); }
        }
        assert!(wrote.is_empty(), "git wrote a file in {wrote:?}");
    }

    /// A pull can bring a tag with the short id of any commit as its name, and git takes `abc1234` for the tag.
    #[test]
    fn a_tag_is_not_taken_for_a_commit() {
        let r = Repo::new("shell-tag", &["a.rs"]);
        r.git(&["branch", "-M", "main"], 0); r.git(&["checkout", "-q", "-b", "side"], 1);
        r.put("a.rs", "side\n", 1); r.git(&["commit", "-qam", "side"], 1); r.git(&["checkout", "-q", "main"], 2);
        let short = git_out(&r.root, &["rev-parse", "--short", "HEAD"]).unwrap();
        r.git(&["tag", short.trim(), "side"], 5); r.git(&["merge", "-q", "side"], 5);
        r.put("a.rs", "side\n", 5);
        let mut p = crate::code::Parser::default();
        r.run(&mut p, "t1", "git pull; test a.rs", 4, 7);
        p.look("me", &mut asks(&r.root), LONG);
        assert!(p.edits.is_empty(), "the merge wrote a.rs: {:?}", r.of(&p, "t1"));
    }

    /// What a merge wrote isn't its command's, though that names it; what the command wrote after it is.
    #[test]
    fn a_merge_and_what_came_after_it() {
        let r = Repo::new("shell-brought", &["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"]);
        r.git(&["branch", "-M", "main"], 0); r.git(&["checkout", "-q", "-b", "side"], 1);
        for f in ["a.rs", "b.rs", "d.rs", "e.rs"] { r.put(f, "side\n", 1); }
        r.git(&["commit", "-qam", "side"], 1); r.git(&["checkout", "-q", "main"], 2);
        r.git(&["merge", "-q", "side"], 5);
        for f in ["a.rs", "d.rs", "e.rs"] { r.put(f, "side\n", 5); }
        r.put("b.rs", "mine\n", 6); r.put("c.rs", "mine\n", 6);
        // d.rs and e.rs were written again since: only the log's lines can tell.
        for f in ["d.rs", "e.rs"] { r.put(f, "later\n", 9); }
        let path = |f: &str| format!("{}\\{f}", r.root);
        let cmd = "git merge side && fix a.rs b.rs c.rs d.rs e.rs";
        let mut p = crate::code::Parser::default();
        r.run(&mut p, "disk", cmd, 4, 7);
        // As the log has them: d.rs with the merge's lines, e.rs with only some of those (the command took the rest away); a.rs and b.rs without any.
        for e in bash("log", &r.root, cmd, [&Repo::at(4), &Repo::at(7)], "", json!({"files":[{"filePath":path("d.rs"),"hunks":hunk("one", "side")},{"filePath":path("e.rs"),"hunks":[{"oldStart":1,"newStart":1,"lines":["-one"]}]}],"changedFiles":[path("a.rs"),path("b.rs")]})) { p.feed(&e); }
        assert_eq!(r.of(&p, "log").len(), 4);
        assert!(p.look("me", &mut asks(&r.root), LONG));
        assert_eq!((r.of(&p, "disk"), r.of(&p, "log")), (vec!["b.rs".to_string(), "c.rs".into()], vec!["b.rs".to_string(), "c.rs".into(), "e.rs".into()]));
        let mut all: Vec<String> = p.touched.iter().map(|f| crate::code::short_path(f, &r.root)).collect(); all.sort();
        assert_eq!(all, ["b.rs", "c.rs", "e.rs"]);
        // In the background: its start has the merge's file, which it writes only later.
        let mut late = crate::code::Parser::default();
        let slow = "git merge side && python fix.py a.rs d.rs";
        let mut l = bash("slow", &r.root, slow, [&Repo::at(4), &Repo::at(5)], "", json!({"files":[{"filePath":path("a.rs"),"hunks":hunk("one", "side")}]}));
        l[1]["toolUseResult"]["backgroundTaskId"] = json!("b1");
        for e in &l { late.feed(e); }
        assert!(late.look("me", &mut asks(&r.root), LONG));
        assert!(late.edits.is_empty() && late.touched.is_empty());
        r.put("a.rs", "mine\n", 8);
        Repo::over(&mut late, "slow", 8);
        assert!(late.look("me", &mut asks(&r.root), LONG));
        // Both looks at once, as after a start of the app.
        let mut both = crate::code::Parser::default();
        for e in &l { both.feed(e); }
        Repo::over(&mut both, "slow", 8);
        both.look("me", &mut asks(&r.root), LONG);
        // The first look gets no answer, and the last one waits for it.
        let mut held = crate::code::Parser::default();
        for e in &l { held.feed(e); }
        Repo::over(&mut held, "slow", 8);
        let mut repos = Repos { broken: Some(GitFail::Failed), breaks: "diff", retry: std::time::Duration::ZERO, ..asks(&r.root) };
        held.look("me", &mut repos, LONG);
        repos.broken = None;
        held.look("me", &mut repos, LONG);
        assert_eq!([&late, &both, &held].map(|p| r.of(p, "slow")), [["a.rs"]; 3]);
        assert!(!held.open());
        r.put("a.rs", "side\n", 5);
        // git gives no answer to that: it is asked again.
        let mut q = crate::code::Parser::default();
        r.run(&mut q, "again", cmd, 4, 7);
        let mut repos = Repos { broken: Some(GitFail::Failed), breaks: "diff", retry: std::time::Duration::ZERO, ..asks(&r.root) };
        assert!(!q.look("me", &mut repos, LONG));
        repos.broken = None;
        assert!(q.look("me", &mut repos, LONG));
        assert_eq!(r.of(&q, "again"), ["b.rs", "c.rs"]);
    }

    /// Two merges with a commit between them that both changed a file, written again since: the log has what they did together.
    #[test]
    fn two_merges_apart_from_each_other() {
        let r = Repo::new("shell-merges", &["a.rs", "b.rs", "c.rs"]);
        r.git(&["branch", "-M", "main"], 0);
        for (side, m) in [("side1", 1), ("side2", 2)] { r.git(&["checkout", "-q", "-b", side], m); for f in ["a.rs", "b.rs"] { r.put(f, &format!("{side}\n"), m); } r.git(&["commit", "-qam", side], m); }
        r.git(&["checkout", "-q", "main"], 3);
        r.git(&["merge", "-q", "side1"], 5);
        r.put("c.rs", "mine\n", 6); r.git(&["commit", "-qam", "fix: c"], 6);
        r.git(&["merge", "-q", "--no-ff", "-m", "merge two", "side2"], 7);
        for f in ["a.rs", "b.rs"] { r.put(f, "later\n", 9); }
        let path = |f: &str| format!("{}\\{f}", r.root);
        let mut p = crate::code::Parser::default();
        // (b.rs has a line that no merge brought: the command's own.)
        let d = json!({"files":[{"filePath":path("a.rs"),"hunks":hunk("one", "side2")},{"filePath":path("b.rs"),"hunks":hunk("one", "mine")}]});
        for e in bash("t", &r.root, "git merge side1 && fix b.rs c.rs && git commit -qam 'fix: c' && git merge --no-ff -m 'merge two' side2 && test a.rs", [&Repo::at(4), &Repo::at(8)], "", d) { p.feed(&e); }
        assert_eq!(r.of(&p, "t"), ["a.rs", "b.rs"]);
        assert!(p.look("me", &mut asks(&r.root), LONG));
        assert_eq!(r.of(&p, "t"), ["b.rs", "c.rs"]);
        assert!(!p.touched.iter().any(|f| f.ends_with("a.rs")), "{:?}", p.touched);
    }

    /// A rebase writes the command's own commit again: that stays the command's.
    #[test]
    fn a_rebase_after_the_commit_takes_nothing_away() {
        let r = Repo::new("shell-rebased", &["a.rs", "b.rs"]);
        r.git(&["branch", "-M", "main"], 0); r.git(&["checkout", "-q", "-b", "side"], 1);
        r.put("b.rs", "side\n", 1); r.git(&["commit", "-qam", "side"], 1); r.git(&["checkout", "-q", "main"], 2);
        r.put("a.rs", "mine\n", 5); r.git(&["commit", "-qam", "fix: a"], 5); r.git(&["rebase", "-q", "side"], 6);
        for f in ["a.rs", "b.rs"] { let t = std::fs::read_to_string(r.dir.join(f)).unwrap(); r.put(f, &t, 6); }
        let mut p = crate::code::Parser::default();
        let d = json!({"files":[{"filePath":format!("{}\\a.rs", r.root),"hunks":hunk("one", "mine")},{"filePath":format!("{}\\b.rs", r.root),"hunks":hunk("one", "side")}]});
        for e in bash("t", &r.root, "fix a.rs && git commit -qam 'fix: a' && git rebase side && test b.rs", [&Repo::at(4), &Repo::at(7)], "", d) { p.feed(&e); }
        p.look("me", &mut asks(&r.root), LONG);
        assert_eq!((r.of(&p, "t"), p.edits[0].counts()), (vec!["a.rs".to_string()], (1, 1)));
        // Files of an earlier commit of the chat that the rebase wrote again, and that were changed since: the log has only what the other branch brought.
        let r = Repo::new("shell-rebased-2", &["x.rs"]);
        r.git(&["branch", "-M", "main"], 0); r.put("a.rs", "1\n2\n3\n4\n5\n6\n7\n8\n9\n", 0); r.git(&["add", "."], 0); r.git(&["commit", "-qm", "a"], 0);
        r.git(&["checkout", "-q", "-b", "side"], 1); r.put("a.rs", "1\n2\n3\n4\n5\n6\n7\n8\nside\n", 1); r.git(&["commit", "-qam", "side"], 1);
        r.git(&["checkout", "-q", "main"], 2); r.put("a.rs", "mine\n2\n3\n4\n5\n6\n7\n8\n9\n", 2); r.git(&["commit", "-qam", "mine"], 2);
        r.git(&["rebase", "-q", "side"], 6); r.put("a.rs", "later\n", 9);
        let mut p = crate::code::Parser::default();
        for e in bash("t", &r.root, "git rebase side && test a.rs", [&Repo::at(4), &Repo::at(7)], "", json!({"files":[{"filePath":format!("{}\\a.rs", r.root),"hunks":hunk("9", "side")}]})) { p.feed(&e); }
        p.look("me", &mut asks(&r.root), LONG);
        assert!(p.edits.is_empty() && p.touched.is_empty(), "{:?}", p.edits);
    }

    /// Commits made in a worktree that the same command merged and removed: all of them, under the folder they were made in, and no Edit twice.
    #[test]
    fn commits_of_a_removed_worktree() {
        let r = Repo::new("shell-removed", &["a.rs", "b.rs", "c.rs"]);
        r.git(&["worktree", "add", "-q", "-b", "gone", "gone"], 1);
        let gone = Repo { dir: r.dir.join("gone"), root: format!("{}\\gone", r.root) };
        gone.put("a.rs", "edit\n", 5); gone.git(&["commit", "-qam", "fix: a"], 5);
        gone.put("b.rs", "script\n", 6); gone.git(&["commit", "-qam", "fix: b"], 6);
        r.put("c.rs", "main\n", 3); r.git(&["commit", "-qam", "main"], 3);
        r.git(&["merge", "-q", "--no-ff", "-m", "merge gone", "gone"], 7);
        r.git(&["worktree", "remove", "--force", "gone"], 7);
        for f in ["a.rs", "b.rs"] { let t = std::fs::read_to_string(r.dir.join(f)).unwrap(); r.put(f, &t, 7); }
        let mut p = crate::code::Parser::default();
        let mut e = edit("e1", &format!("{}\\a.rs", gone.root), [&Repo::at(2), &Repo::at(2)], false);
        e[1]["toolUseResult"] = json!({"structuredPatch":hunk("one", "edit")});
        for e in &e { p.feed(e); }
        let cmd = |go: &str| format!("cd {go} && git commit -qam 'fix: a' && python fix.py b.rs && git commit -qam 'fix: b' && cd '{}' && git merge --no-ff -m 'merge gone' gone && git worktree remove --force gone", r.root);
        r.run(&mut p, "t", &cmd("gone"), 4, 8);
        // (The folder can't be known: what the command names shows where it was merged.)
        r.run(&mut p, "lost", &cmd("$W"), 4, 8);
        // (Two that are gone, and both commits have the message: which one it was made in isn't known either.)
        r.run(&mut p, "two", &format!("cd gone2 && git commit -qam 'fix: a'; git commit -qam 'fix: b'; cd ..; {} && git worktree remove gone2", cmd("gone")), 4, 8);
        p.look("me", &mut asks(&r.root), LONG);
        assert_eq!(r.of(&p, "two"), ["b.rs"]);
        // What else the command went into, and committed in with another message, is no matter: gone too, or not known.
        for before in ["cd scratch && ls; cd ..", "cd gone2 && git commit -qam 'fix: z'; cd ..", "git -C \"$X\" commit -qam 'docs: z'", "git -C /tmp/x commit -qam 'docs: z'"] {
            let mut q = crate::code::Parser::default();
            r.run(&mut q, "q", &format!("{before}; {}", cmd("gone")), 4, 8);
            q.look("me", &mut asks(&r.root), LONG);
            assert_eq!(r.of(&q, "q"), ["gone/a.rs", "gone/b.rs"], "{before}");
        }
        assert_eq!((r.of(&p, "t"), r.of(&p, "lost")), (vec!["gone/b.rs".to_string()], vec!["b.rs".to_string()]));
        assert_eq!(p.edits.iter().find(|e| e.tool_id == "t").unwrap().counts(), (1, 1));
    }

    /// The same, where the message or the folder of one commit can't be told by its own text.
    #[test]
    fn commits_of_two_removed_worktrees() {
        let r = Repo::new("shell-removed-2", &["a.rs", "b.rs"]);
        r.git(&["branch", "-M", "main"], 0);
        for (w, m) in [("gone1", 5), ("gone2", 6)] {
            r.git(&["worktree", "add", "-q", "-b", w, w], 1);
            let g = Repo { dir: r.dir.join(w), root: format!("{}\\{w}", r.root) };
            // (b.rs is in both.)
            if m == 5 { g.put("a.rs", "two\n", 5); } else { g.git(&["merge", "-q", "gone1"], 5); }
            g.put("b.rs", &format!("{w}\n"), m); g.git(&["commit", "-qam", if m == 5 { "fix: a" } else { "fix: b" }], m);
        }
        r.git(&["merge", "-q", "--no-ff", "-m", "merge gone", "gone2"], 7);
        for w in ["gone1", "gone2"] { r.git(&["worktree", "remove", "--force", w], 7); }
        for f in ["a.rs", "b.rs"] { let t = std::fs::read_to_string(r.dir.join(f)).unwrap(); r.put(f, &t, 7); }
        let end = "git merge --no-ff -m 'merge gone' gone2";
        let shows = |cmd: &str| { let mut p = crate::code::Parser::default(); r.run(&mut p, "t", cmd, 4, 8); p.look("me", &mut asks(&r.root), LONG); r.of(&p, "t") };
        // A heredoc's text stands before the next commit, and isn't that one's message: with two folders gone it isn't known whose, with one it is.
        let mail = "git -C gone1 commit -aF - <<'EOF'\nfix: a\nEOF\n";
        assert_eq!(shows(&format!("{mail}git -C gone2 commit -qam 'docs: z'; {end}")), Vec::<String>::new());
        assert_eq!(shows(&format!("{mail}git commit -qam 'docs: z'; {end}")), ["gone1/a.rs", "gone1/b.rs"]);
        assert_eq!(shows(&format!("{mail}git -C \"$X\" commit -qam 'docs: z'; {end}")), ["gone1/a.rs", "gone1/b.rs"]);
        // The commit after a heredoc still has its own message, and what stands before a command is no part of it.
        assert_eq!(shows(&format!("{mail}git -C gone2 commit -qam 'fix: b'; {end}")), ["gone2/b.rs"]);
        for before in ["# then the fix\n", "ls && \\\n", "(ls); ", "GIT_AUTHOR_NAME=\"A B\" "] {
            assert_eq!(shows(&format!("git -C \"$X\" commit -qam 'docs: z'\n{before}git -C gone1 commit -qam 'fix: a'; {end}")), ["gone1/a.rs", "gone1/b.rs"], "{before}");
        }
        // A file of a commit whose folder is known and of one whose isn't shows in both: better than lines that show nowhere.
        assert_eq!(shows(&format!("git -C gone1 commit -qam 'fix: a'; git -C \"$W\" commit -qam 'fix: b'; {end}; test b.rs")), ["b.rs", "gone1/a.rs", "gone1/b.rs"]);
    }

    /// While a script runs in the background another chat's commands write files it was given.
    #[test]
    fn another_chats_shell_while_a_script_runs() {
        let files = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "f.rs", "g.rs", "h.rs"];
        let r = Repo::new("shell-others", &files);
        let (mut mine, mut other) = (crate::code::Parser::default(), crate::code::Parser::default());
        r.launch(&mut mine, "slow", "python fix.py a.rs b.rs c.rs d.rs e.rs f.rs g.rs h.rs", 1);
        r.launch(&mut mine, "sure", "sleep 9; sed -i s/a/b/ a.rs", 1);
        r.launch(&mut other, "long", "python all.py e.rs", 1); r.launch(&mut other, "tried", "cargo test && sed -i s/one/two/ g.rs", 1);
        for (f, m) in files.iter().zip([4, 5, 6, 7, 8, 8, 8, 8]) { r.put(f, "two\n", m); }
        // (With what the log has. One got the user's no, one wrote f.rs before the script did, one failed after its `sed` or before it: not known.)
        for (id, cmd, from, to, file) in [("sed", "sed -i s/one/two/ a.rs", 4, 4, "a.rs"), ("script", "python fix.py b.rs", 5, 5, "b.rs"), ("test", "cargo test c.rs", 6, 6, "c.rs"), ("before", "sed -i s/one/two/ d.rs", 2, 3, "d.rs"), ("no", "sed -i s/one/two/ g.rs", 2, 9, "g.rs"), ("quiet", "sed -i s/one/two/ f.rs", 2, 9, ""), ("fail", "sed -i s/one/two/ h.rs && cargo test", 8, 8, "")] {
            let mut l = bash(id, &r.root, cmd, [&Repo::at(from), &Repo::at(to)], "", json!({"changedFiles":if file.is_empty() { vec![] } else { vec![format!("{}\\{file}", r.root)] }}));
            if matches!(id, "no" | "fail") { l[1]["message"]["content"][0]["is_error"] = json!(true); l[1]["toolUseResult"] = json!("Error: x"); }
            for e in &l { other.feed(e); }
        }
        Repo::over(&mut mine, "slow", 9); Repo::over(&mut mine, "sure", 9); Repo::over(&mut other, "long", 9);
        other.feed_jsonl(&over("tried", &Repo::at(9)).to_string().replace("completed", "failed"));
        let mut repos = asks(&r.root);
        repos.shells(mine.ran.iter().map(|x| ("me", x)).chain(other.ran.iter().map(|x| ("other", x))).collect::<Vec<_>>());
        mine.look("me", &mut repos, LONG); other.look("other", &mut repos, LONG);
        assert_eq!(r.of(&other, "tried"), ["g.rs"]);
        assert_eq!((r.of(&mine, "slow"), r.of(&mine, "sure")), (vec!["c.rs".to_string(), "d.rs".into(), "e.rs".into(), "f.rs".into(), "g.rs".into(), "h.rs".into()], vec!["a.rs".to_string()]));
        assert_eq!(r.of(&other, "fail"), ["h.rs"]);
        assert_eq!((r.of(&other, "sed"), r.of(&other, "script"), r.of(&other, "long")), (vec!["a.rs".to_string()], vec!["b.rs".to_string()], vec!["e.rs".to_string()]));
    }

    /// Git is off in the project until the user says that they trust it: what a chat's commands did there waits for that, and isn't lost.
    #[test]
    fn commands_wait_for_the_users_yes() {
        let r = Repo::new("shell-trust", &["a.rs"]);
        let (mut repos, mut p) = (asks(&r.root), crate::code::Parser::default());
        crate::trust::tests::only(&[]);
        r.put("a.rs", "new\n", 26); r.git(&["commit", "-qam", "fix: a"], 26);
        r.run(&mut p, "it", "git commit -qam 'fix: a'", 25, 27);
        for _ in 0..GIVE_UP + 2 { assert!(!p.look("me", &mut repos, LONG)); }
        assert!(p.waits() && !p.due(&mut repos), "nothing to ask git for meanwhile");
        let mut slow = crate::code::Parser::default();
        r.launch(&mut slow, "slow", "python fix.py a.rs", 25); Repo::over(&mut slow, "slow", 27);
        assert!(!slow.look("me", &mut repos, LONG) && slow.waits() && !slow.due(&mut repos), "nor for one in the background that is over");
        // Also in a project the user trusts: what was done there shows without waiting.
        let other = Repo::new("shell-trust-2", &["b.rs"]);
        other.put("b.rs", "new\n", 26); other.git(&["commit", "-qam", "fix: b"], 26);
        crate::trust::tests::only(&[Path::new(&other.root)]);
        repos.projects([r.root.clone(), other.root.clone()]);
        let mut both = crate::code::Parser::default();
        r.run(&mut both, "both", &format!("cd '{}' && git commit -qam 'fix: b'", other.root), 25, 27);
        assert!(both.look("me", &mut repos, LONG) && !both.waits());
        // One that went into both: what it did in the trusted one shows now, the rest after the click, and nothing twice.
        let mut mixed = crate::code::Parser::default();
        r.run(&mut mixed, "mixed", &format!("git commit -qam 'fix: a' && cd '{}' && git commit -qam 'fix: b'", other.root), 25, 27);
        repos.broken = Some(GitFail::Failed); repos.retry = std::time::Duration::ZERO;
        assert!(!mixed.look("me", &mut repos, LONG) && mixed.due(&mut repos), "git failed in the trusted one: that is tried again without a click");
        repos.broken = None;
        assert!(mixed.look("me", &mut repos, LONG) && !mixed.waits() && !mixed.due(&mut repos));
        assert_eq!(r.of(&mixed, "mixed").len(), 1);
        let first = mixed.edits.clone();
        assert!(!mixed.look("me", &mut repos, LONG) && mixed.edits == first);
        crate::trust::tests::only(&[Path::new(&other.root), Path::new(&r.root)]);
        repos.projects([r.root.clone(), other.root.clone()]);
        assert!(mixed.due(&mut repos) && mixed.look("me", &mut repos, LONG) && !mixed.due(&mut repos));
        assert_eq!((mixed.edits.len(), mixed.edits.iter().filter(|e| e.path.ends_with("a.rs")).count()), (2, 1), "{:?}", mixed.edits);
        // A folder of a larger repo is trusted: the repo's root is where git is asked.
        std::fs::create_dir(Path::new(&r.root).join("in")).unwrap();
        crate::trust::tests::only(&[&Path::new(&r.root).join("in")]);
        repos.projects([format!("{}\\in", r.root)]);
        assert!(p.due(&mut repos) && p.look("me", &mut repos, LONG) && !p.waits());
        assert_eq!(r.of(&p, "it"), ["a.rs"]);
    }

    /// A file that leads to another PC keeps git off in the project: what a command did there waits until it is gone. Its worktree is another folder.
    #[test]
    fn commands_wait_while_a_file_leads_away() {
        let r = Repo::new("shell-far", &["a.rs"]);
        let one = format!("{}\\.worktrees\\one", r.root);
        r.git(&["worktree", "add", "-q", "-b", "one", &one], 1);
        let tree = Repo { dir: r.dir.join(".worktrees/one"), root: one.clone() };
        tree.put("a.rs", "tree\n", 26); tree.git(&["commit", "-qam", "fix: tree"], 26);
        r.put("a.rs", "new\n", 26); r.git(&["commit", "-qam", "fix: a"], 26);
        std::fs::create_dir(r.dir.join("got")).unwrap(); std::fs::write(r.dir.join("got/.git"), "gitdir: //./C:/nowhere\n").unwrap();
        let (mut repos, mut p) = (asks(&r.root), crate::code::Parser::default());
        repos.retry = std::time::Duration::ZERO;
        r.run(&mut p, "it", "git commit -qam 'fix: a'", 25, 27);
        for _ in 0..GIVE_UP + 2 { assert!(!p.look("me", &mut repos, LONG)); }
        assert!(p.waits() && !p.due(&mut repos) && repos.fails.is_empty(), "no try is used up");
        let mut both = crate::code::Parser::default();
        r.run(&mut both, "both", &format!("git commit -qam 'fix: a' && cd '{one}' && git commit -qam 'fix: tree'"), 25, 27);
        assert!(both.look("me", &mut repos, LONG) && !both.waits() && both.open() && !both.due(&mut repos));
        assert_eq!(r.of(&both, "both"), [".worktrees/one/a.rs"]);
        std::fs::remove_dir_all(r.dir.join("got")).unwrap();
        for q in [&mut p, &mut both] { repos.projects([r.root.clone()]); assert!(q.due(&mut repos) && q.look("me", &mut repos, LONG) && !q.waits() && !q.due(&mut repos)); }
        assert_eq!((r.of(&p, "it"), both.edits.len()), (vec!["a.rs".to_string()], 2));
    }

    /// What a repo's own files say of its worktrees isn't opened when it lies on another PC (`//./C:/..` is a device to Windows, and leads back here).
    #[cfg(windows)]
    #[test]
    fn worktrees_on_another_pc_arent_opened() {
        let r = Repo::new("shell-trees-far", &["a.rs"]);
        let one = format!("{}/.worktrees/one", r.root);
        r.git(&["worktree", "add", "-q", "-b", "one", &one], 1);
        let real = |p: &str| std::fs::canonicalize(p).unwrap();
        let all = |p: &str| { let mut v = worktrees(p); v.sort(); v };
        let both = { let mut v = vec![real(&r.root), real(&one)]; v.sort(); v };
        assert_eq!((all(&r.root), all(&one)), (both.clone(), both));
        let own = r.dir.join(".git/worktrees/one");
        let device = |p: &Path| format!("//./{}\n", p.to_string_lossy().replace('\\', "/"));
        let was = std::fs::read(own.join("gitdir")).unwrap();
        let to = device(&Path::new(&one).join(".git")); assert!(Path::new(to.trim()).exists(), "it can be opened");
        std::fs::write(own.join("gitdir"), to).unwrap(); assert_eq!(all(&r.root), [real(&r.root)]);
        std::fs::write(own.join("gitdir"), was).unwrap();
        std::fs::write(own.join("commondir"), device(&r.dir.join(".git"))).unwrap(); assert!(all(&one).is_empty());
    }

    /// A script in the background counts for what it names once it is over, but not for what another chat's Edit wrote meanwhile.
    #[test]
    fn slow_scripts_and_edits_meanwhile() {
        let r = Repo::new("shell-slow", &["a.rs", "b.rs", "c.rs"]);
        let (mut repos, mut p) = (asks(&r.root), crate::code::Parser::default());
        let path = |f: &str| format!("{}\\{f}", r.root);
        r.launch(&mut p, "slow", "nice -n 19 python fix.py a.rs b.rs c.rs", 1);
        r.launch(&mut p, "gone", "cd \"$ROOT\" && sleep 5 && sed -i s/a/b/ a.rs", 1);
        assert!(!p.look("me", &mut repos, LONG));
        for (f, m) in [("a.rs", 5), ("b.rs", 6), ("c.rs", 7)] { r.put(f, "late\n", m); }
        Repo::over(&mut p, "slow", 9); Repo::over(&mut p, "gone", 9);
        let (b, c) = (path("b.rs").to_uppercase(), path("c.rs"));
        let t = |m: u32| crate::util::parse_iso(&Repo::at(m)).unwrap();
        repos.edits([("other", b.as_str(), t(5), t(6)), ("other", c.as_str(), t(2), t(3)), ("me", c.as_str(), t(6), t(8))]);
        assert!(p.waits() && p.look("me", &mut repos, LONG) && !p.waits());
        assert_eq!((r.of(&p, "slow"), r.of(&p, "gone")), (vec!["a.rs".to_string(), "c.rs".into()], vec!["a.rs".to_string()]));

        // The chat's own Edits while a command runs: one that worked wrote the file, one that failed didn't.
        for (f, m) in [("a.rs", 12), ("b.rs", 12)] { r.put(f, "again\n", m); }
        for e in edit("e1", &path("a.rs"), [&Repo::at(12), &Repo::at(12)], false).into_iter().chain(edit("e2", &path("b.rs"), [&Repo::at(12), &Repo::at(12)], true)) { p.feed(&e); }
        r.run(&mut p, "both", "python fix.py a.rs b.rs", 11, 13);
        assert!(p.look("me", &mut repos, LONG));
        assert_eq!(r.of(&p, "both"), ["b.rs"]);
        assert_eq!(p.written().map(|w| crate::code::short_path(w.0, &r.root)).collect::<Vec<_>>(), ["a.rs"]);
    }

    /// What a background command showed when it went there isn't shown again at its end.
    #[test]
    fn a_background_commands_two_looks_add_up() {
        let names = |d: &str, n: usize| (0..COMMIT_FILES + n).map(|i| format!("{d}/f{i:03}.rs")).collect::<Vec<_>>();
        let r = Repo::new("shell-two-looks", &["a.rs"]);
        let mut p = crate::code::Parser::default();
        r.put("a.rs", "two\n", 1);
        for f in names("one", 5) { r.put(&f, "x\n", 1); }
        r.git(&["add", "one"], 1); r.git(&["commit", "-qm", "feat: one"], 1);
        r.launch(&mut p, "t", "sed -i s/one/two/ a.rs; git add one; git commit -qm 'feat: one'; cargo test; git commit -qam 'feat: two'", 1);
        p.look("me", &mut asks(&r.root), LONG);
        let rest = |p: &crate::code::Parser| p.edits.iter().map(|e| e.rest).sum::<usize>();
        assert!(p.edits.iter().any(|e| e.path.ends_with("a.rs") && e.counts() == (0, 0)) && rest(&p) == 5);
        for f in names("two", 9) { r.put(&f, "y\n", 3); }
        r.git(&["add", "two"], 4); r.git(&["commit", "-qam", "feat: two"], 4);
        Repo::over(&mut p, "t", 6);
        assert!(p.look("me", &mut asks(&r.root), LONG));
        let a: Vec<_> = p.edits.iter().filter(|e| e.path.ends_with("\\a.rs")).map(|e| e.counts()).collect();
        assert_eq!(a, [(1, 1)], "its lines take the place of the bare name");
        // (a.rs is one of the second commit's first hundred.)
        assert_eq!((rest(&p), r.of(&p, "t").len(), p.touched.len()), (5 + 10, 2 * COMMIT_FILES, 1 + names("one", 5).len() + names("two", 9).len()));
    }

    #[test]
    fn a_repo_that_changes_between_two_tries() {
        let r = Repo::new("shell-root", &["a.rs", "in/b.rs"]);
        r.put("in/b.rs", "two\n", 2);
        std::fs::create_dir_all(r.dir.join("in/.git")).unwrap();
        let mut repos = Repos { broken: Some(GitFail::Failed), retry: std::time::Duration::ZERO, ..Default::default() };
        repos.projects([r.root.clone(), format!("{}\\in", r.root)]);
        let run = |repos: &mut Repos, run: &mut ShellRun| repos.more("me", run, |_| Some(HashSet::new()));
        let shell = |cwd: &str| { let mut s = Shells::default(); let [a, b] = bash("t", cwd, "fix b.rs; git commit -qF m", [&Repo::at(1), &Repo::at(3)], "", Value::Null); s.call(&a, &a["message"]["content"][0]); s.result(&b, &b["message"]["content"][0]).unwrap() };
        let mut other = shell(&r.root);
        for _ in 0..2 { assert!(run(&mut repos, &mut other).is_none()); }
        let mut one = shell(&format!("{}\\in", r.root));
        assert!(run(&mut repos, &mut one).is_none());
        assert_eq!(one.fails.as_ref().unwrap().2, 1);
        // Now the folder is part of the outer repo, whose earlier failures aren't this command's.
        std::fs::remove_dir(r.dir.join("in/.git")).unwrap();
        repos.retry = LONG;
        assert!(run(&mut repos, &mut one).is_none());
        assert_eq!(one.fails.as_ref().unwrap().2, 1, "not asked: no failure more");
        (repos.retry, repos.broken) = (std::time::Duration::ZERO, None);
        assert_eq!(run(&mut repos, &mut one).unwrap().files.iter().map(|f| crate::code::short_path(&f.path, &r.root)).collect::<Vec<_>>(), ["in/b.rs"]);
        // One git command that ran into its time limit: the repo's others wait too.
        let mut repos = Repos { broken: Some(GitFail::TimedOut), ..asks(&r.root) };
        assert!(run(&mut repos, &mut shell(&r.root)).is_none());
        assert_eq!(repos.fails.iter().map(|(k, f)| (k.1.as_str(), f.0)).collect::<Vec<_>>(), [("", 1)]);
        // Only the log takes that long: the files on disk are found all the same, at the end.
        let mut repos = Repos { broken: Some(GitFail::TimedOut), breaks: "log", retry: std::time::Duration::ZERO, ..asks(&r.root) };
        let mut slow = shell(&format!("{}\\in", r.root));
        repos.retry = LONG;
        assert!(run(&mut repos, &mut slow).is_none());
        repos.retry = std::time::Duration::ZERO;
        assert!(run(&mut repos, &mut slow).is_none());
        assert_eq!(run(&mut repos, &mut slow).unwrap().files.len(), 1);
        // Only the file list does: the commits are found.
        r.git(&["commit", "-qam", "m"], 3);
        let mut repos = Repos { broken: Some(GitFail::TimedOut), breaks: "ls-files", ..asks(&r.root) };
        let mut slow = shell(&r.root);
        slow.cmd = "git commit -qam m".into();
        for _ in 0..GIVE_UP - 1 { assert!(run(&mut repos, &mut slow).is_none()); for f in repos.fails.values_mut() { f.1 -= std::time::Duration::from_secs(60); } }
        let found = run(&mut repos, &mut slow).unwrap().files;
        assert!(found.len() == 1 && found[0].patch.is_array(), "with its lines: {found:?}");
        // The failures of other commands' git don't use up this one's tries: it goes without git's part only after git was asked for it.
        let other = |repos: &mut Repos| { repos.fails.insert((r.root.replace('\\', "/"), String::new()), (repos.fails.values().map(|f| f.0).sum::<u32>() + 1, std::time::Instant::now())); };
        let mut repos = Repos { retry: LONG, ..asks(&r.root) };
        let mut behind = shell(&r.root);
        behind.cmd = "git commit -qam m".into();
        for _ in 0..GIVE_UP + 1 { other(&mut repos); assert!(run(&mut repos, &mut behind).is_none()); }
        repos.retry = std::time::Duration::ZERO;
        assert!(run(&mut repos, &mut behind).unwrap().files[0].patch.is_array());
        // A list from before the file was added is no answer, unless there is no other.
        let mut repos = asks(&r.root);
        assert!(repos.tracked(&r.root.replace('\\', "/")));
        r.put("new.rs", "one\n", 2); r.git(&["add", "new.rs"], 2);
        for t in repos.tracked.values_mut() { t.0 -= std::time::Duration::from_secs(TRACKED_SECS + 1); }
        (repos.broken, repos.retry) = (Some(GitFail::Failed), std::time::Duration::ZERO);
        let mut new = shell(&r.root);
        new.cmd = "python fix.py new.rs in/b.rs".into();
        assert!(run(&mut repos, &mut new).is_none());
        let mut old = new.clone();
        for _ in 0..GIVE_UP - 2 { assert!(run(&mut repos, &mut old).is_none()); }
        let names = |f: Found| { let mut v: Vec<String> = f.files.iter().map(|f| crate::code::short_path(&f.path, &r.root)).collect(); v.sort(); v };
        assert_eq!(names(run(&mut repos, &mut old).unwrap()), ["in/b.rs"]);
        repos.broken = None;
        assert_eq!(names(run(&mut repos, &mut new).unwrap()), ["in/b.rs", "new.rs"]);
    }

    #[test]
    fn a_big_commit_names_its_other_files_and_drops_no_edit() {
        use crate::code::{Parser, KEEP_EDITS};
        let names: Vec<String> = (0..COMMIT_FILES + 7).map(|i| format!("d/f{i:03}.rs")).collect();
        let r = Repo::new("shell-big", &["a.rs"]);
        for f in &names { r.put(f, "x\n", 2); }
        r.git(&["add", "."], 3); r.git(&["commit", "-qm", "feat: many"], 3);
        let mut p = Parser::default();
        for i in 0..KEEP_EDITS { p.feed(&json!({"type":"assistant","timestamp":Repo::at(1),"message":{"content":[{"type":"tool_use","id":format!("e{i}"),"name":"Edit","input":{"file_path":format!("{}\\a.rs", r.root),"old_string":"a","new_string":"b"}}]}})); }
        r.run(&mut p, "t1", "git commit -m 'feat: many'", 2, 4);
        assert!(p.look("me", &mut asks(&r.root), LONG));
        p.trim();
        assert_eq!((p.edits.iter().filter(|e| e.tool == "Edit").count(), r.of(&p, "t1").len(), p.touched.len()), (KEEP_EDITS, COMMIT_FILES, names.len()));
        let last = p.edits.iter().rfind(|e| e.tool_id == "t1").unwrap();
        assert!(last.rest == 7 && last.hunks.last().unwrap().lines[0].contains("7 more files") && last.counts() == (1, 0));
        let mut out = vec!["d/f000.rs".to_string()];
        add_shell_paths(&mut out, &p.touched, &r.root);
        assert_eq!(out.len(), names.len());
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
