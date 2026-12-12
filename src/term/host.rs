//! Detached terminal host (board step 79 fills this in). Stub so step 79 never touches main.rs:
//! `term::run_from_args` already routes `--term-host` to `run` and `--term-selftest` ends with `selftest`.

/// `catz-code.exe --term-host ...`: own a `Pty`, serve it over loopback, survive dashboard restarts. Returns the exit code.
pub fn run(_args: &[String]) -> i32 {
    eprintln!("--term-host: not implemented yet (board step 79)");
    2
}

/// Host checks run at the end of `--term-selftest`. Returns true when they pass (the stub has nothing to check).
pub fn selftest() -> bool {
    println!("term host selftest: skipped (host not written yet, board step 79)");
    true
}
