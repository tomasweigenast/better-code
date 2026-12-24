//! Finds Ctrl-] in what the user types.

const DETACH: u8 = 0x1d;

/// Longer than any encoding of the key.
const MAX_KEY: usize = 32;

/// Splits the input into what is for the session and the key that detaches,
/// even if its sequence comes in several reads.
#[derive(Default)]
pub struct Detach {
    /// The start of a sequence that could be the key.
    held: Vec<u8>,
}

impl Detach {
    /// What to send to the session, and whether the key was after it.
    pub fn feed(&mut self, bytes: &[u8]) -> (Vec<u8>, bool) {
        let mut input = std::mem::take(&mut self.held);
        input.extend_from_slice(bytes);
        let mut at = 0;
        while let Some(i) = input[at..].iter().position(|b| matches!(*b, DETACH | 0x1b)) {
            at += i;
            if input[at] == DETACH {
                input.truncate(at);
                return (input, true);
            }
            match key(&input[at..]) {
                Key::Detach => {
                    input.truncate(at);
                    return (input, true);
                }
                Key::Other => at += 1,
                Key::Cut => {
                    self.held = input.split_off(at);
                    break;
                }
            }
        }
        (input, false)
    }

    /// Whether something is held back, waiting for the rest.
    pub fn pending(&self) -> bool {
        !self.held.is_empty()
    }

    /// The rest did not come: it was another key, such as Escape.
    pub fn flush(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }
}

enum Key {
    Detach,
    Other,
    Cut,
}

fn key(bytes: &[u8]) -> Key {
    let Some(rest) = bytes.strip_prefix(b"\x1b[") else {
        return if bytes == b"\x1b" { Key::Cut } else { Key::Other };
    };
    let Some(end) = rest.iter().position(|b| !matches!(b, b'0'..=b'9' | b';' | b':')) else {
        return if rest.len() < MAX_KEY { Key::Cut } else { Key::Other };
    };
    let params = std::str::from_utf8(&rest[..end]).unwrap_or_default();
    let fields: Vec<&str> = params.split(';').collect();
    let (code, mods) = match (rest[end], &fields[..]) {
        // Kitty: code[:shifted[:base layout]];mods[:event][;text]u
        (b'u', [code, mods, ..]) => (*code, *mods),
        // xterm's modifyOtherKeys: 27;mods;code~
        (b'~', ["27", mods, code]) => (*code, *mods),
        _ => return Key::Other,
    };
    let mut mods = mods.split(':');
    let bits = mods.next().and_then(|m| m.parse::<u16>().ok()).unwrap_or(1).saturating_sub(1);
    let released = mods.next() == Some("3");
    // Shift and Alt may be needed to type a bracket; the locks don't matter.
    let (ctrl, others) = (bits & 4 != 0, bits & (8 | 16 | 32) != 0);
    if ctrl && !others && !released && code.split(':').any(|c| c == "93") { Key::Detach } else { Key::Other }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [&str; 10] = [
        "\x1d",
        "\x1b[93;5u",
        "\x1b[93;5:1u",
        "\x1b[93;5:2u",
        "\x1b[93;69u",  // caps lock
        "\x1b[93;133u", // num lock
        "\x1b[93:125;5u",
        "\x1b[43::93;5u", // another layout
        "\x1b[93;5;93u",
        "\x1b[27;5;93~",
    ];

    #[test]
    fn finds_the_key_however_it_is_split() {
        for key in KEYS {
            let input = format!("añ\x1b[A{key}rest");
            for cut in 0..input.len() {
                let mut detach = Detach::default();
                let (mut sent, mut found) = detach.feed(&input.as_bytes()[..cut]);
                if !found {
                    let (more, f) = detach.feed(&input.as_bytes()[cut..]);
                    sent.extend(more);
                    found = f;
                }
                assert!(found, "{key:?} cut at {cut}");
                assert_eq!(sent, "añ\x1b[A".as_bytes(), "{key:?} cut at {cut}");
            }
        }
    }

    #[test]
    fn everything_else_goes_through() {
        for text in [
            "hola ]",
            "\x1b[93u",
            "\x1b[93;1u",
            "\x1b[93;5:3u",
            "\x1b[93;13u", // with Command
            "\x1b[94;5u",
            "\x1b[27;5;94~",
            "\x1b[93;5~",
            "\x1b\x1b[A",
            "\x1b[<0;93;5M",
            "\x1b[200~x\x1b[201~",
            "\x1bOP",
        ] {
            for cut in 0..=text.len() {
                let mut detach = Detach::default();
                let mut sent = Vec::new();
                for part in [&text.as_bytes()[..cut], &text.as_bytes()[cut..]] {
                    let (bytes, found) = detach.feed(part);
                    assert!(!found, "{text:?}");
                    sent.extend(bytes);
                }
                sent.extend(detach.flush());
                assert_eq!(sent, text.as_bytes(), "{text:?} cut at {cut}");
            }
        }
    }

    #[test]
    fn holds_only_what_could_be_the_key() {
        let mut detach = Detach::default();
        assert_eq!(detach.feed(b"a\x1b"), (b"a".to_vec(), false));
        assert!(detach.pending());
        assert_eq!(detach.flush(), b"\x1b");
        assert!(!detach.pending());
        let long = format!("\x1b[{}", "1".repeat(MAX_KEY));
        assert_eq!(detach.feed(long.as_bytes()).0, long.as_bytes());
    }
}
