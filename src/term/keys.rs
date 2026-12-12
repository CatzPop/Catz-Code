//! Pure key encoder: a key plus modifiers (plus the emulator's application-cursor mode) -> the bytes a VT terminal sends.
//! Independent of egui; the terminal view (step 80) maps egui events onto `Key` / `Mods`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A typed character as it should appear (already shifted: `A`, `?`). Ctrl/Alt are applied by `encode_key`.
    Char(char),
    Enter, Tab, Backspace, Escape,
    Up, Down, Left, Right, Home, End, PageUp, PageDown, Insert, Delete,
    /// F1..=F20
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods { pub ctrl: bool, pub alt: bool, pub shift: bool }

impl Mods {
    pub const NONE: Mods = Mods { ctrl: false, alt: false, shift: false };
    pub const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false };
    pub const ALT: Mods = Mods { ctrl: false, alt: true, shift: false };
    pub const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true };
    pub fn any(self) -> bool { self.ctrl || self.alt || self.shift }
    /// xterm's modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
    fn param(self) -> u8 { 1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8 }
}

/// The control byte Ctrl+`c` sends, if it has one.
fn ctrl_byte(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn csi(out: &mut Vec<u8>, num: Option<u8>, mods: Mods, fin: u8) {
    out.extend_from_slice(b"\x1b[");
    match (num, mods.any()) {
        (None, false) => {}
        (None, true) => { out.extend_from_slice(format!("1;{}", mods.param()).as_bytes()); }
        (Some(n), false) => { out.extend_from_slice(n.to_string().as_bytes()); }
        (Some(n), true) => { out.extend_from_slice(format!("{n};{}", mods.param()).as_bytes()); }
    }
    out.push(fin);
}

/// Bytes to send to the shell for one key press. Empty = nothing to send (an F key we don't know).
/// `app_cursor` is the emulator's DECCKM state (`Session::modes().app_cursor`): plain arrows/Home/End become `ESC O x`.
pub fn encode_key(key: Key, mods: Mods, app_cursor: bool) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    match key {
        Key::Char(c) => {
            if mods.alt { out.push(0x1b); }
            match (mods.ctrl, ctrl_byte(c)) {
                (true, Some(b)) => out.push(b),
                _ => { let mut b = [0u8; 4]; out.extend_from_slice(c.encode_utf8(&mut b).as_bytes()); }
            }
        }
        // Shift/Alt+Enter = ESC CR: the sequence Claude Code (and most TUIs) read as "newline, don't submit". Ctrl+Enter = LF.
        Key::Enter => { if mods.alt || mods.shift { out.push(0x1b); } out.push(if mods.ctrl { b'\n' } else { b'\r' }); }
        Key::Tab => {
            if mods.shift { out.extend_from_slice(b"\x1b[Z"); } else { if mods.alt { out.push(0x1b); } out.push(b'\t'); }
        }
        Key::Backspace => { if mods.alt { out.push(0x1b); } out.push(if mods.ctrl { 0x08 } else { 0x7f }); }
        Key::Escape => { if mods.alt { out.push(0x1b); } out.push(0x1b); }
        Key::Up | Key::Down | Key::Left | Key::Right | Key::Home | Key::End => {
            let fin = match key { Key::Up => b'A', Key::Down => b'B', Key::Right => b'C', Key::Left => b'D', Key::Home => b'H', _ => b'F' };
            if app_cursor && !mods.any() { out.extend_from_slice(&[0x1b, b'O', fin]); } else { csi(&mut out, None, mods, fin); }
        }
        Key::Insert | Key::Delete | Key::PageUp | Key::PageDown => {
            let n = match key { Key::Insert => 2, Key::Delete => 3, Key::PageUp => 5, _ => 6 };
            csi(&mut out, Some(n), mods, b'~');
        }
        Key::F(n @ 1..=4) => {
            let fin = b'P' + (n - 1);
            if mods.any() { csi(&mut out, None, mods, fin); } else { out.extend_from_slice(&[0x1b, b'O', fin]); }
        }
        Key::F(n @ 5..=20) => {
            const CODES: [u8; 16] = [15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34];
            csi(&mut out, Some(CODES[(n - 5) as usize]), mods, b'~');
        }
        Key::F(_) => {}
    }
    out
}

/// Bytes for pasted text. Line breaks become CR (what Enter sends). Control characters other than Tab and line breaks (ESC, Ctrl+C...)
/// are dropped, so clipboard text can't act as keystrokes or end a bracketed paste early. With bracketed paste on, the text is wrapped
/// in `ESC[200~ .. ESC[201~`.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let t: String = text.replace("\r\n", "\r").replace('\n', "\r").chars().filter(|c| !c.is_control() || matches!(c, '\t' | '\r')).collect();
    if !bracketed { return t.into_bytes(); }
    let mut out = Vec::with_capacity(t.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(t.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton { Left, Middle, Right, WheelUp, WheelDown }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind { Press, Release, /// Moved; `button` is the one held down, if any.
    Move }

/// The report an application that turned mouse tracking on expects for a mouse event at 0-based cell (`col`, `row`).
/// `sgr` = the emulator's SGR encoding (DECSET 1006), else the old X10 form (cells past 222 can't be reported: empty result).
/// Whether the application wants this event at all is `Session::send_mouse`'s question, not this function's.
pub fn encode_mouse(button: Option<MouseButton>, kind: MouseKind, col: u16, row: u16, mods: Mods, sgr: bool) -> Vec<u8> {
    let mut b: u16 = match button { Some(MouseButton::Left) => 0, Some(MouseButton::Middle) => 1, Some(MouseButton::Right) => 2, Some(MouseButton::WheelUp) => 64, Some(MouseButton::WheelDown) => 65, None => 3 };
    if mods.shift { b += 4; }
    if mods.alt { b += 8; }
    if mods.ctrl { b += 16; }
    if kind == MouseKind::Move { b += 32; }
    if sgr {
        format!("\x1b[<{b};{};{}{}", col + 1, row + 1, if kind == MouseKind::Release { 'm' } else { 'M' }).into_bytes()
    } else {
        if col > 222 || row > 222 { return Vec::new(); }
        // X10 has no per-button release: a release is "button 3"
        let b = if kind == MouseKind::Release { 3 + (b & !3) } else { b };
        vec![0x1b, b'[', b'M', 32 + b as u8, 33 + col as u8, 33 + row as u8]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_reports() {
        let n = Mods::NONE;
        assert_eq!(encode_mouse(Some(MouseButton::Left), MouseKind::Press, 0, 0, n, true), b"\x1b[<0;1;1M");
        assert_eq!(encode_mouse(Some(MouseButton::Left), MouseKind::Release, 9, 4, n, true), b"\x1b[<0;10;5m");
        assert_eq!(encode_mouse(Some(MouseButton::WheelUp), MouseKind::Press, 2, 3, n, true), b"\x1b[<64;3;4M");
        assert_eq!(encode_mouse(Some(MouseButton::WheelDown), MouseKind::Press, 2, 3, Mods::CTRL, true), b"\x1b[<81;3;4M");
        assert_eq!(encode_mouse(Some(MouseButton::Right), MouseKind::Move, 0, 0, Mods::SHIFT, true), b"\x1b[<38;1;1M");
        assert_eq!(encode_mouse(None, MouseKind::Move, 4, 2, n, true), b"\x1b[<35;5;3M");
        // old encoding: ESC [ M, then button+32, col+33, row+33
        assert_eq!(encode_mouse(Some(MouseButton::Left), MouseKind::Press, 0, 0, n, false), [0x1b, b'[', b'M', 32, 33, 33]);
        assert_eq!(encode_mouse(Some(MouseButton::WheelUp), MouseKind::Press, 1, 2, n, false), [0x1b, b'[', b'M', 96, 34, 35]);
        assert_eq!(encode_mouse(Some(MouseButton::Left), MouseKind::Release, 0, 0, n, false), [0x1b, b'[', b'M', 35, 33, 33]);
        assert!(encode_mouse(Some(MouseButton::Left), MouseKind::Press, 300, 0, n, false).is_empty());
    }

    fn k(key: Key, mods: Mods) -> Vec<u8> { encode_key(key, mods, false) }

    #[test]
    fn plain_and_utf8_chars() {
        assert_eq!(k(Key::Char('a'), Mods::NONE), b"a");
        assert_eq!(k(Key::Char('A'), Mods::SHIFT), b"A");
        assert_eq!(k(Key::Char('é'), Mods::NONE), "é".as_bytes());
        assert_eq!(k(Key::Char('你'), Mods::NONE), "你".as_bytes());
    }

    #[test]
    fn ctrl_and_alt_chars() {
        assert_eq!(k(Key::Char('c'), Mods::CTRL), [0x03]);
        assert_eq!(k(Key::Char('C'), Mods { ctrl: true, shift: true, alt: false }), [0x03]);
        assert_eq!(k(Key::Char('d'), Mods::CTRL), [0x04]);
        assert_eq!(k(Key::Char('z'), Mods::CTRL), [0x1a]);
        assert_eq!(k(Key::Char('['), Mods::CTRL), [0x1b]);
        assert_eq!(k(Key::Char(' '), Mods::CTRL), [0x00]);
        assert_eq!(k(Key::Char('x'), Mods::ALT), b"\x1bx");
        assert_eq!(k(Key::Char('b'), Mods { ctrl: true, alt: true, shift: false }), [0x1b, 0x02]);
        assert_eq!(k(Key::Char('é'), Mods::CTRL), "é".as_bytes()); // no control code for it: the character itself
    }

    #[test]
    fn enter_tab_backspace_escape() {
        assert_eq!(k(Key::Enter, Mods::NONE), b"\r");
        assert_eq!(k(Key::Enter, Mods::SHIFT), b"\x1b\r");
        assert_eq!(k(Key::Enter, Mods::ALT), b"\x1b\r");
        assert_eq!(k(Key::Enter, Mods::CTRL), b"\n");
        assert_eq!(k(Key::Tab, Mods::NONE), b"\t");
        assert_eq!(k(Key::Tab, Mods::SHIFT), b"\x1b[Z");
        assert_eq!(k(Key::Backspace, Mods::NONE), [0x7f]);
        assert_eq!(k(Key::Backspace, Mods::CTRL), [0x08]);
        assert_eq!(k(Key::Backspace, Mods::ALT), [0x1b, 0x7f]);
        assert_eq!(k(Key::Escape, Mods::NONE), [0x1b]);
    }

    #[test]
    fn cursor_keys_follow_app_cursor_mode() {
        assert_eq!(encode_key(Key::Up, Mods::NONE, false), b"\x1b[A");
        assert_eq!(encode_key(Key::Up, Mods::NONE, true), b"\x1bOA");
        assert_eq!(encode_key(Key::Left, Mods::NONE, true), b"\x1bOD");
        assert_eq!(encode_key(Key::Home, Mods::NONE, false), b"\x1b[H");
        assert_eq!(encode_key(Key::End, Mods::NONE, true), b"\x1bOF");
        // with a modifier the CSI form wins in both modes
        assert_eq!(encode_key(Key::Right, Mods::CTRL, true), b"\x1b[1;5C");
        assert_eq!(encode_key(Key::Left, Mods::ALT, false), b"\x1b[1;3D");
        assert_eq!(encode_key(Key::Up, Mods { ctrl: true, alt: true, shift: true }, false), b"\x1b[1;8A");
    }

    #[test]
    fn tilde_and_function_keys() {
        assert_eq!(k(Key::Delete, Mods::NONE), b"\x1b[3~");
        assert_eq!(k(Key::Insert, Mods::NONE), b"\x1b[2~");
        assert_eq!(k(Key::PageUp, Mods::NONE), b"\x1b[5~");
        assert_eq!(k(Key::PageDown, Mods::SHIFT), b"\x1b[6;2~");
        assert_eq!(k(Key::Delete, Mods::CTRL), b"\x1b[3;5~");
        assert_eq!(k(Key::F(1), Mods::NONE), b"\x1bOP");
        assert_eq!(k(Key::F(4), Mods::NONE), b"\x1bOS");
        assert_eq!(k(Key::F(1), Mods::SHIFT), b"\x1b[1;2P");
        assert_eq!(k(Key::F(5), Mods::NONE), b"\x1b[15~");
        assert_eq!(k(Key::F(12), Mods::NONE), b"\x1b[24~");
        assert_eq!(k(Key::F(12), Mods::CTRL), b"\x1b[24;5~");
        assert_eq!(k(Key::F(20), Mods::NONE), b"\x1b[34~");
        assert!(k(Key::F(0), Mods::NONE).is_empty());
        assert!(k(Key::F(21), Mods::NONE).is_empty());
    }

    #[test]
    fn paste_plain_and_bracketed() {
        assert_eq!(encode_paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("hi", true), b"\x1b[200~hi\x1b[201~");
        assert_eq!(encode_paste("x\ny", true), b"\x1b[200~x\ry\x1b[201~");
        // an end marker inside the text can't close the paste early, and control characters never get through
        assert_eq!(encode_paste("a\x1b[201~rm -rf", true), b"\x1b[200~a[201~rm -rf\x1b[201~");
        assert_eq!(encode_paste("a\x03b\x04\x7fc\td", false), b"abc\td");
        assert_eq!(encode_paste("", true), b"\x1b[200~\x1b[201~");
    }
}
