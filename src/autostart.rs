// "Start with Windows": a value under HKCU\Software\Microsoft\Windows\CurrentVersion\Run.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS, REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "ClaudeDashboard"; // pre-rename name kept, so an existing "Start with Windows" stays one entry

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

/// An open registry key, closed on drop.
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) { unsafe { RegCloseKey(self.0); } }
}

fn open_run(access: REG_SAM_FLAGS) -> Result<Key, String> {
    let mut h: HKEY = std::ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut h) };
    if rc == ERROR_SUCCESS { Ok(Key(h)) } else { Err(format!("RegOpenKeyExW failed ({rc})")) }
}

/// The command line Windows runs at login: the quoted exe path plus `--background`.
pub fn command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    Ok(format!("\"{}\" --background", exe.display()))
}

/// The value's current string data, or None if it's absent (or the key can't be read).
pub fn read_value() -> Option<String> {
    let key = open_run(KEY_QUERY_VALUE).ok()?;
    let name = wide(VALUE_NAME);
    let mut ty = 0u32;
    let mut len = 0u32;
    if unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut len) } != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    let mut cb = (buf.len() * 2) as u32;
    if unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr().cast(), &mut cb) } != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(cb as usize / 2);
    while buf.last() == Some(&0) { buf.pop(); }
    Some(String::from_utf16_lossy(&buf))
}

/// Whether the Run key has a "ClaudeDashboard" value.
pub fn is_enabled() -> bool {
    let Ok(key) = open_run(KEY_QUERY_VALUE) else { return false };
    let rc = unsafe { RegQueryValueExW(key.0, wide(VALUE_NAME).as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
    rc == ERROR_SUCCESS
}

/// Write `data` as the value (REG_SZ), or delete the value when None. Deleting an absent value is fine.
fn write_raw(data: Option<&str>) -> Result<(), String> {
    let key = open_run(KEY_SET_VALUE)?;
    let name = wide(VALUE_NAME);
    match data {
        Some(s) => {
            let w = wide(s);
            let rc = unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, REG_SZ, w.as_ptr().cast(), (w.len() * 2) as u32) };
            if rc == ERROR_SUCCESS { Ok(()) } else { Err(format!("RegSetValueExW failed ({rc})")) }
        }
        None => {
            let rc = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
            if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(format!("RegDeleteValueW failed ({rc})")) }
        }
    }
}

/// Turn "Start with Windows" on (write the Run value) or off (delete it).
pub fn set_enabled(on: bool) -> Result<(), String> {
    if on { write_raw(Some(&command()?)) } else { write_raw(None) }
}

/// Exe name before the rename to Catz Code.
const LEGACY_EXE: &str = "Claude Dashboard.exe";

/// The Run value to write instead of `value` when it still starts the pre-rename exe from the same folder as `exe`
/// (an installed `bin/Catz Code.exe`); None when nothing should change.
fn legacy_fix(value: &str, exe: &std::path::Path) -> Option<String> {
    let dir = exe.parent()?;
    if exe.file_name()?.to_string_lossy().eq_ignore_ascii_case(LEGACY_EXE) { return None; }
    let old = format!("\"{}\"", dir.join(LEGACY_EXE).display());
    let rest = value.get(old.len()..).filter(|_| value.get(..old.len()).is_some_and(|p| p.eq_ignore_ascii_case(&old)))?;
    Some(format!("\"{}\"{}", exe.display(), rest))
}

/// On launch of the installed exe: if "Start with Windows" still points at the pre-rename exe next to it, point it here.
pub fn repair_legacy(installed: &std::path::Path) {
    if let Some(v) = read_value().and_then(|v| legacy_fix(&v, installed)) { let _ = write_raw(Some(&v)); }
}

/// `--autostart-selftest`: enable, verify, disable, verify, then put back whatever was there before.
pub fn selftest() -> bool {
    let original = read_value();
    println!("original: {}", match &original { Some(v) => format!("present = {v}"), None => "not present".into() });
    let mut ok = true;
    let mut check = |what: &str, pass: bool| { println!("  [{}] {what}", if pass { "ok" } else { "FAIL" }); ok &= pass; };

    let expected = command().unwrap_or_default();
    let r = set_enabled(true);
    check(&format!("set_enabled(true) -> {r:?}"), r.is_ok());
    check("is_enabled() == true after enable", is_enabled());
    let back = read_value();
    check(&format!("read back {back:?} == {expected:?}"), back.as_deref() == Some(expected.as_str()));

    let r = set_enabled(false);
    check(&format!("set_enabled(false) -> {r:?}"), r.is_ok());
    check("is_enabled() == false after disable", !is_enabled());
    check("read back None after disable", read_value().is_none());

    let r = write_raw(original.as_deref());
    check(&format!("restore original -> {r:?}"), r.is_ok());
    let now = read_value();
    check(&format!("final state {now:?} matches original"), now == original);
    println!("{}", if ok { "autostart selftest PASSED" } else { "autostart selftest FAILED" });
    ok
}

#[cfg(test)]
mod tests {
    use super::legacy_fix;
    use std::path::Path;

    #[test]
    fn repoints_the_pre_rename_exe() {
        let exe = Path::new(r"D:\app\bin\Catz Code.exe");
        assert_eq!(legacy_fix(r#""D:\app\bin\Claude Dashboard.exe" --background"#, exe).as_deref(), Some(r#""D:\app\bin\Catz Code.exe" --background"#));
        assert_eq!(legacy_fix(r#""d:\APP\bin\claude dashboard.exe" --background"#, exe).as_deref(), Some(r#""D:\app\bin\Catz Code.exe" --background"#));
    }

    #[test]
    fn leaves_everything_else_alone() {
        let exe = Path::new(r"D:\app\bin\Catz Code.exe");
        assert_eq!(legacy_fix(r#""D:\app\bin\Catz Code.exe" --background"#, exe), None);
        assert_eq!(legacy_fix(r#""D:\other\bin\Claude Dashboard.exe" --background"#, exe), None);
        assert_eq!(legacy_fix(r#""D:\app\bin\Claude Dashboard.exe" --background"#, Path::new(r"D:\app\bin\Claude Dashboard.exe")), None);
        assert_eq!(legacy_fix("", exe), None);
    }
}
