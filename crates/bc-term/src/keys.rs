use alacritty_terminal::term::TermMode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// Command on macOS, the Windows/super key elsewhere.
    pub cmd: bool,
}

impl Mods {
    /// The modifier parameter of CSI sequences (1 = none).
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.param() > 1
    }
}

/// The bytes a key press sends to the program.
///
/// `None` means the key is not for this function: it either types text, which
/// must go through the platform's text input so dead keys and Option-composed
/// characters (`ñ`, `@` on a Spanish layout) work, or is an app shortcut.
pub fn encode_key(key: &str, m: Mods, mode: TermMode) -> Option<Vec<u8>> {
    if m.cmd {
        // Line editing shortcuts macOS users expect.
        return match (key, m.shift || m.alt || m.ctrl) {
            ("left", false) => Some(vec![0x01]),
            ("right", false) => Some(vec![0x05]),
            ("backspace", false) => Some(vec![0x15]),
            _ => None,
        };
    }
    let kitty = mode.intersects(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC);
    let all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);

    // Keys with the same sequences in legacy and kitty modes.
    let letter = |c: char| {
        Some(if m.any() {
            format!("\x1b[1;{}{c}", m.param()).into_bytes()
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        })
    };
    let tilde = |n: u8| {
        Some(if m.any() {
            format!("\x1b[{n};{}~", m.param()).into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        })
    };
    let f1_f4 = |c: char| {
        Some(if m.any() {
            format!("\x1b[1;{}{c}", m.param()).into_bytes()
        } else {
            format!("\x1bO{c}").into_bytes()
        })
    };
    let only_alt = m.alt && !m.shift && !m.ctrl;
    match key {
        // Word movement: ESC b/f is what shells and readline bind.
        "left" if only_alt && !kitty => return Some(b"\x1bb".to_vec()),
        "right" if only_alt && !kitty => return Some(b"\x1bf".to_vec()),
        "up" => return letter('A'),
        "down" => return letter('B'),
        "right" => return letter('C'),
        "left" => return letter('D'),
        "home" => return letter('H'),
        "end" => return letter('F'),
        "insert" => return tilde(2),
        "delete" => return tilde(3),
        "pageup" => return tilde(5),
        "pagedown" => return tilde(6),
        "f1" => return f1_f4('P'),
        "f2" => return f1_f4('Q'),
        "f3" => return if kitty { tilde(13) } else { f1_f4('R') },
        "f4" => return f1_f4('S'),
        "f5" => return tilde(15),
        "f6" => return tilde(17),
        "f7" => return tilde(18),
        "f8" => return tilde(19),
        "f9" => return tilde(20),
        "f10" => return tilde(21),
        "f11" => return tilde(23),
        "f12" => return tilde(24),
        _ => {}
    }

    let csi_u = |code: u32| {
        Some(if m.any() {
            format!("\x1b[{code};{}u", m.param()).into_bytes()
        } else {
            format!("\x1b[{code}u").into_bytes()
        })
    };
    let legacy = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if m.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        Some(out)
    };
    match key {
        "escape" if kitty => return csi_u(27),
        "escape" => return legacy(b"\x1b"),
        "enter" if kitty && (m.any() || all) => return csi_u(13),
        // Without the kitty protocol Shift+Enter is indistinguishable from
        // Enter. ESC CR (Alt+Enter) is what TUIs such as Claude Code take as
        // "new line", and what they configure other terminals to send.
        "enter" if m.shift => return Some(b"\x1b\r".to_vec()),
        "enter" => return legacy(b"\r"),
        "tab" if kitty && ((m.any() && !(m.shift && m.param() == 2)) || all) => return csi_u(9),
        "tab" if m.shift => return legacy(b"\x1b[Z"),
        "tab" => return legacy(b"\t"),
        "backspace" if kitty && (m.any() || all) => return csi_u(127),
        "backspace" if m.ctrl => return legacy(b"\x08"),
        "backspace" => return legacy(b"\x7f"),
        _ => {}
    }

    let c = match key {
        "space" => ' ',
        _ => {
            let mut chars = key.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => c,
                _ => return None,
            }
        }
    };
    if !m.ctrl {
        return None; // text
    }
    if kitty {
        return csi_u(c.to_ascii_lowercase() as u32);
    }
    let byte = match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 & 0x1f,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    };
    legacy(&[byte])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { shift: false, alt: false, ctrl: false, cmd: false };
    const SHIFT: Mods = Mods { shift: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const CMD: Mods = Mods { cmd: true, ..NONE };
    const KITTY: TermMode = TermMode::DISAMBIGUATE_ESC_CODES;

    #[test]
    fn encodes() {
        let legacy = TermMode::NONE;
        for (key, mods, mode, want) in [
            ("enter", NONE, legacy, Some("\r")),
            ("enter", SHIFT, legacy, Some("\x1b\r")),
            ("enter", ALT, legacy, Some("\x1b\r")),
            ("enter", NONE, KITTY, Some("\r")),
            ("enter", SHIFT, KITTY, Some("\x1b[13;2u")),
            ("escape", NONE, legacy, Some("\x1b")),
            ("escape", NONE, KITTY, Some("\x1b[27u")),
            ("tab", NONE, legacy, Some("\t")),
            ("tab", SHIFT, legacy, Some("\x1b[Z")),
            ("tab", SHIFT, KITTY, Some("\x1b[Z")),
            ("tab", CTRL, KITTY, Some("\x1b[9;5u")),
            ("backspace", NONE, legacy, Some("\x7f")),
            ("backspace", ALT, legacy, Some("\x1b\x7f")),
            ("up", NONE, legacy, Some("\x1b[A")),
            ("up", NONE, TermMode::APP_CURSOR, Some("\x1bOA")),
            ("up", CTRL, TermMode::APP_CURSOR, Some("\x1b[1;5A")),
            ("left", ALT, legacy, Some("\x1bb")),
            ("left", CMD, legacy, Some("\x01")),
            ("backspace", CMD, legacy, Some("\x15")),
            ("pageup", NONE, legacy, Some("\x1b[5~")),
            ("f5", SHIFT, legacy, Some("\x1b[15;2~")),
            ("c", CTRL, legacy, Some("\x03")),
            ("c", CTRL, KITTY, Some("\x1b[99;5u")),
            ("[", CTRL, legacy, Some("\x1b")),
            ("space", CTRL, legacy, Some("\0")),
            // Text and app shortcuts are left to the caller.
            ("a", NONE, legacy, None),
            ("a", SHIFT, KITTY, None),
            ("n", ALT, legacy, None),
            ("c", CMD, legacy, None),
        ] {
            let got = encode_key(key, mods, mode);
            assert_eq!(got.as_deref(), want.map(str::as_bytes), "{key} {mods:?} {mode:?}");
        }
    }
}
