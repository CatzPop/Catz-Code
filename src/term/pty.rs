//! ConPTY (`CreatePseudoConsole`) wrapper: one child process attached to a pseudo console, raw VT bytes in and out.
//! No emulator here (see `mod.rs` `Session`). Two phases so the owner can wire its link before any output arrives:
//! `Pty::new` creates the console and the (suspended) process, `Pty::run` starts the reader/waiter threads and resumes it.
//! The child lives in a kill-on-close job, so dropping the `Pty` (or the host that owns it) takes the whole tree with it.
use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, SetConsoleCtrlHandler, COORD, HPCON};
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList, ResumeThread, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

/// What to run. `cmdline` is a full Windows command line (`cmd.exe /k`, `"C:\path\claude.exe" --resume x`), not an argv.
#[derive(Clone, Debug, Default)]
pub struct PtyOpts {
    pub cmdline: String,
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
    /// Added to (or replacing) the parent's environment. Empty = inherit as is.
    pub env: Vec<(String, String)>,
}

enum Msg { Data(Vec<u8>), Resize(u16, u16) }

struct Shared {
    /// 0 once closed. Never held across a blocking call except the quick `ResizePseudoConsole`.
    hpc: Mutex<isize>,
    process: isize,
    job: isize,
    pid: u32,
}

impl Shared {
    fn close_hpc(&self) {
        let h = std::mem::take(&mut *self.hpc.lock().unwrap_or_else(|e| e.into_inner()));
        if h != 0 { unsafe { ClosePseudoConsole(h as HPCON); } }
    }
    fn kill(&self) {
        unsafe {
            if self.job != 0 { TerminateJobObject(self.job as HANDLE, 1); }
            TerminateProcess(self.process as HANDLE, 1); // no job (assign failed), or the process left it
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let h = std::mem::take(&mut *self.hpc.lock().unwrap_or_else(|e| e.into_inner()));
        // ClosePseudoConsole can wait for unread output on older Windows; never block a drop on it.
        if h != 0 { std::thread::spawn(move || unsafe { ClosePseudoConsole(h as HPCON); }); }
        unsafe {
            CloseHandle(self.process as HANDLE);
            if self.job != 0 { CloseHandle(self.job as HANDLE); }
        }
    }
}

pub struct Pty {
    sh: Arc<Shared>,
    tx: mpsc::Sender<Msg>,
    reader: Mutex<Option<std::io::PipeReader>>,
    main_thread: isize,
    started: AtomicBool,
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() }

fn coord(cols: u16, rows: u16) -> COORD { COORD { X: cols.clamp(1, i16::MAX as u16) as i16, Y: rows.clamp(1, i16::MAX as u16) as i16 } }

/// The parent's environment plus `extra`, as the sorted UTF-16 block CreateProcessW wants.
fn env_block(extra: &[(String, String)]) -> Vec<u16> {
    let mut vars: Vec<(String, std::ffi::OsString)> = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v))).collect();
    for (k, v) in extra {
        vars.retain(|(k2, _)| !k2.eq_ignore_ascii_case(k));
        vars.push((k.clone(), v.into()));
    }
    vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut out = Vec::new();
    for (k, v) in vars {
        out.extend(k.encode_utf16());
        out.push('=' as u16);
        out.extend(v.encode_wide());
        out.push(0);
    }
    out.push(0);
    if out.len() == 1 { out.push(0); }
    out
}

fn os_err(what: &str) -> io::Error { let e = io::Error::last_os_error(); io::Error::new(e.kind(), format!("{what}: {e}")) }

impl Pty {
    /// Create the pseudo console and the process (suspended). Nothing runs and no output is read until `run`.
    pub fn new(o: &PtyOpts) -> io::Result<Pty> {
        let (in_r, in_w) = io::pipe()?; // conhost reads in_r, we write in_w
        let (out_r, out_w) = io::pipe()?; // conhost writes out_w, we read out_r
        unsafe {
            let mut hpc: HPCON = 0;
            let hr = CreatePseudoConsole(coord(o.cols, o.rows), in_r.as_raw_handle() as HANDLE, out_w.as_raw_handle() as HANDLE, 0, &mut hpc);
            if hr < 0 { return Err(io::Error::other(format!("CreatePseudoConsole failed: HRESULT {:#010x}", hr as u32))); }
            drop(in_r); // conhost holds its own copies now; keeping ours would stop the reader from ever seeing EOF
            drop(out_w);

            let mut size = 0usize;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size); // fails on purpose: it reports the size
            let mut list_buf = vec![0usize; size.div_ceil(std::mem::size_of::<usize>()).max(1)];
            let list = list_buf.as_mut_ptr() as *mut c_void;
            if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 { let e = os_err("InitializeProcThreadAttributeList"); ClosePseudoConsole(hpc); return Err(e); }
            // The attribute value is the HPCON itself, not a pointer to it.
            if UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, hpc as *const c_void, std::mem::size_of::<HPCON>(), std::ptr::null_mut(), std::ptr::null()) == 0 {
                let e = os_err("UpdateProcThreadAttribute");
                DeleteProcThreadAttributeList(list);
                ClosePseudoConsole(hpc);
                return Err(e);
            }

            let mut si: STARTUPINFOEXW = std::mem::zeroed();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.lpAttributeList = list;
            // Invalid std handles on purpose: without them a child of a process whose own stdio is redirected (a selftest run from a pipe,
            // a detached host) writes to that stdio instead of the pseudo console. The console replaces them with its own.
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
            si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
            si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
            let mut cmdline: Vec<u16> = o.cmdline.encode_utf16().chain(std::iter::once(0)).collect();
            let cwd = o.cwd.as_ref().map(|p| wide(p.as_os_str()));
            let env = if o.env.is_empty() { None } else { Some(env_block(&o.env)) };
            let mut flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED;
            if env.is_some() { flags |= CREATE_UNICODE_ENVIRONMENT; }
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            // A process started with CREATE_NEW_PROCESS_GROUP (the terminal and chat hosts are) has Ctrl+C switched off, and every child inherits that:
            // a Ctrl+C sent to the shell would do nothing to whatever it runs. Switch it back on for this process before the child is created.
            SetConsoleCtrlHandler(None, 0);
            // bInheritHandles = FALSE: nothing of ours is inherited.
            // No CREATE_NO_WINDOW / DETACHED_PROCESS: they would detach the child from the pseudo console.
            let ok = CreateProcessW(std::ptr::null(), cmdline.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, flags, env.as_ref().map_or(std::ptr::null(), |e| e.as_ptr() as *const c_void), cwd.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()), &si.StartupInfo, &mut pi);
            let err = if ok == 0 { Some(os_err(&format!("CreateProcessW({})", o.cmdline))) } else { None };
            DeleteProcThreadAttributeList(list);
            drop(list_buf);
            if let Some(e) = err { ClosePseudoConsole(hpc); return Err(e); }

            let mut job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null() {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                // BREAKAWAY_OK: a dashboard started from this shell can leave the job (`leave_kill_job` in main.rs), so ending the shell doesn't end it.
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
                let set = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const c_void, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
                if set == 0 || AssignProcessToJobObject(job, pi.hProcess) == 0 { CloseHandle(job); job = std::ptr::null_mut(); }
            }
            let sh = Arc::new(Shared { hpc: Mutex::new(hpc), process: pi.hProcess as isize, job: job as isize, pid: pi.dwProcessId });

            let (tx, rx) = mpsc::channel::<Msg>();
            let sh2 = sh.clone();
            let mut input = in_w;
            std::thread::Builder::new().name("term-write".into()).spawn(move || {
                // One thread for input and resizes: callers (the UI thread) never block on the pipe or on conhost.
                for m in rx {
                    match m {
                        Msg::Data(b) => { let _ = input.write_all(&b).and_then(|_| input.flush()); } // a broken pipe (child gone) must not stop later resizes
                        Msg::Resize(c, r) => {
                            let h = *sh2.hpc.lock().unwrap_or_else(|e| e.into_inner());
                            if h != 0 { ResizePseudoConsole(h as HPCON, coord(c, r)); }
                        }
                    }
                }
            }).map_err(|e| { sh.kill(); CloseHandle(pi.hThread); e })?; // no writer thread: don't leave the suspended child behind
            Ok(Pty { sh, tx, reader: Mutex::new(Some(out_r)), main_thread: pi.hThread as isize, started: AtomicBool::new(false) })
        }
    }

    pub fn pid(&self) -> u32 { self.sh.pid }

    /// Start reading output and resume the process. `on_output` gets raw VT bytes in order on one thread. `on_exit` runs once,
    /// after the process ended and the output was drained. Does nothing the second time.
    pub fn run(&self, mut on_output: impl FnMut(&[u8]) + Send + 'static, on_exit: impl FnOnce(u32) + Send + 'static) {
        if self.started.swap(true, Ordering::SeqCst) { return; }
        let Some(mut rd) = self.reader.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let base = Instant::now();
        let last = Arc::new(AtomicU64::new(0)); // ms since `base` of the last output
        let done = Arc::new(AtomicBool::new(false));
        let (last2, done2) = (last.clone(), done.clone());
        let _ = std::thread::Builder::new().name("term-read".into()).spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match rd.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => { last2.store(base.elapsed().as_millis() as u64, Ordering::Relaxed); on_output(&buf[..n]); }
                }
            }
            done2.store(true, Ordering::SeqCst);
        });
        let sh = self.sh.clone();
        let _ = std::thread::Builder::new().name("term-wait".into()).spawn(move || {
            unsafe {
                WaitForSingleObject(sh.process as HANDLE, INFINITE);
                let mut code = 0u32;
                GetExitCodeProcess(sh.process as HANDLE, &mut code);
                // The reader gets no EOF when the child exits (the pseudo console lives until it is closed), and the last
                // output may still be on its way: wait until it goes quiet, then close the console while the reader drains.
                let exited = Instant::now();
                loop {
                    let idle = (base.elapsed().as_millis() as u64).saturating_sub(last.load(Ordering::Relaxed));
                    if done.load(Ordering::SeqCst) || (exited.elapsed() >= Duration::from_millis(150) && idle >= 150) || exited.elapsed() >= Duration::from_secs(2) { break; }
                    std::thread::sleep(Duration::from_millis(10));
                }
                sh.close_hpc();
                let t = Instant::now();
                while !done.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(10)); }
                on_exit(code);
            }
        });
        unsafe { ResumeThread(self.main_thread as HANDLE); CloseHandle(self.main_thread as HANDLE); }
    }

    /// Queue bytes for the child's stdin (does not block).
    pub fn write(&self, bytes: &[u8]) { if !bytes.is_empty() { let _ = self.tx.send(Msg::Data(bytes.to_vec())); } }
    /// Queue a console resize (does not block).
    pub fn resize(&self, cols: u16, rows: u16) { let _ = self.tx.send(Msg::Resize(cols, rows)); }
    /// Kill the child and everything it started.
    pub fn kill(&self) { self.sh.kill(); }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if !self.started.load(Ordering::SeqCst) { unsafe { CloseHandle(self.main_thread as HANDLE); } } // never resumed: the thread handle is still ours
        self.sh.kill();
    }
}
