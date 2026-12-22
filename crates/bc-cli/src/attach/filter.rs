//! Takes the questions to the terminal out of a session's output. The core
//! already answered them; the user's terminal would answer again, and its
//! answer would arrive as if the user had typed it.

const ESC: u8 = 0x1b;
/// Asks for the terminal's "answerback" message.
const ENQ: u8 = 0x05;

#[derive(Default)]
pub struct Filter {
    /// Whether the program is on the alternate screen.
    pub alternate: bool,
    /// A string that started in a previous chunk goes on. Only happens with
    /// very long ones, which are never questions. True if a BEL ends it.
    string: Option<bool>,
}

impl Filter {
    /// What to write of a chunk of output.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        let mut rest = bytes;
        if let Some(bell) = self.string {
            let Some(len) = string_len(rest, bell) else {
                return bytes.into();
            };
            self.string = None;
            out.extend_from_slice(&rest[..len]);
            rest = &rest[len..];
        }
        while let Some(i) = rest.iter().position(|b| matches!(*b, ESC | ENQ)) {
            out.extend_from_slice(&rest[..i]);
            rest = &rest[i..];
            let (len, question) = if rest[0] == ENQ { (1, true) } else { self.sequence(rest) };
            if !question {
                out.extend_from_slice(&rest[..len]);
            }
            rest = &rest[len..];
        }
        out.extend_from_slice(rest);
        out
    }

    /// The length of the sequence at the start of `bytes`, and whether it is a
    /// question.
    fn sequence(&mut self, bytes: &[u8]) -> (usize, bool) {
        match bytes.get(1) {
            Some(b'[') => {
                let Some(end) = bytes[2..].iter().position(|b| matches!(*b, 0x40..=0x7e | ESC)) else {
                    return (bytes.len(), false);
                };
                let end = end + 2;
                if bytes[end] == ESC {
                    return (end, false); // abandoned
                }
                (end + 1, self.csi(&bytes[2..end], bytes[end]))
            }
            Some(&kind @ (b']' | b'P' | b'_' | b'^' | b'X')) => {
                let bell = kind == b']';
                let Some(len) = string_len(&bytes[2..], bell) else {
                    self.string = Some(bell);
                    return (bytes.len(), false);
                };
                let mut end = 2 + len;
                let content = bytes[2..end].strip_suffix(b"\x07").unwrap_or(&bytes[2..end]);
                let question = match kind {
                    b']' => osc(content),
                    // XTGETTCAP and DECRQSS.
                    b'P' => content.starts_with(b"+q") || content.starts_with(b"$q"),
                    // Kitty graphics support.
                    b'_' => graphics(content),
                    _ => false,
                };
                if bytes[end..].starts_with(b"\x1b\\") {
                    end += 2;
                }
                (end, question)
            }
            // DECID, an old way to ask for the attributes.
            Some(b'Z') => (2, true),
            Some(b'c') => {
                self.alternate = false;
                (2, false)
            }
            // The next one starts a sequence of its own.
            Some(&ESC) | None => (1, false),
            Some(_) => (2, false),
        }
    }

    /// Whether a control sequence is a question. Notes the alternate screen.
    fn csi(&mut self, params: &[u8], end: u8) -> bool {
        let private = params.first().copied().filter(|b| matches!(b, b'<'..=b'?'));
        let params = &params[private.is_some() as usize..];
        let numbers = params.iter().position(|b| matches!(b, 0x20..=0x2f)).unwrap_or(params.len());
        let (params, intermediate) = params.split_at(numbers);
        let mut params = params.split(|&b| b == b';');
        match (private, intermediate, end) {
            (Some(b'?'), b"", b'h' | b'l') => {
                if params.any(|p| matches!(p, b"47" | b"1047" | b"1049")) {
                    self.alternate = end == b'h';
                }
                false
            }
            // Device attributes.
            (None | Some(b'>' | b'='), b"", b'c') => true,
            // Status and cursor position. With ">" it is a setting.
            (None | Some(b'?'), b"", b'n') => true,
            // XTVERSION.
            (Some(b'>'), b"", b'q') => true,
            // Modes.
            (None | Some(b'?'), b"$", b'p') => true,
            // Kitty keyboard, graphics limits and xterm's keyboard.
            (Some(b'?'), b"", b'u' | b'S' | b'm') => true,
            // Window and cell sizes, position, title. The rest does things.
            (None, b"", b't') => {
                matches!(
                    params.next(),
                    Some(b"11" | b"13" | b"14" | b"15" | b"16" | b"18" | b"19" | b"20" | b"21")
                )
            }
            // Terminal parameters, checksum and state of the screen.
            (None, b"", b'x') | (None, b"*", b'y') | (None, b"$", b'w') => true,
            _ => false,
        }
    }
}

/// The length of a string's content with the BEL that ends it, or up to the
/// escape that does. `None` if it goes on.
fn string_len(bytes: &[u8], bell: bool) -> Option<usize> {
    let end = bytes.iter().position(|&b| b == ESC || bell && b == 7)?;
    Some(if bytes[end] == ESC { end } else { end + 1 })
}

/// Colors and the clipboard, asked for with a "?" where the value would go.
fn osc(content: &[u8]) -> bool {
    let mut fields = content.split(|&b| b == b';');
    match fields.next() {
        Some(b"4" | b"5" | b"10" | b"11" | b"12" | b"13" | b"14" | b"15" | b"16" | b"17" | b"18" | b"19")
        | Some(b"22" | b"52") => fields.any(|f| f == b"?"),
        Some(b"21") => fields.any(|f| f.ends_with(b"=?")),
        _ => false,
    }
}

fn graphics(content: &[u8]) -> bool {
    let Some(content) = content.strip_prefix(b"G") else { return false };
    let control = content.split(|&b| b == b';').next().unwrap_or_default();
    control.split(|&b| b == b',').any(|f| f == b"a=q")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(text: &str) -> String {
        String::from_utf8(Filter::default().feed(text.as_bytes())).unwrap()
    }

    #[test]
    fn questions_are_removed() {
        for question in [
            "\x1b[c",
            "\x1b[0c",
            "\x1b[>c",
            "\x1b[>0c",
            "\x1b[=c",
            "\x1b[5n",
            "\x1b[6n",
            "\x1b[?6n",
            "\x1b[?996n",
            "\x1b[>q",
            "\x1b[>0q",
            "\x1b[?2026$p",
            "\x1b[4$p",
            "\x1b[?u",
            "\x1b[?1;1;0S",
            "\x1b[?4m",
            "\x1b[14t",
            "\x1b[14;2t",
            "\x1b[18t",
            "\x1b[x",
            "\x1b]10;?\x07",
            "\x1b]11;?\x1b\\",
            "\x1b]4;1;?\x1b\\",
            "\x1b]52;c;?\x07",
            "\x1b]21;foreground=?\x1b\\",
            "\x1bP+q544e\x1b\\",
            "\x1bP$qm\x1b\\",
            "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
            "\x1bZ",
            "\x05",
        ] {
            assert_eq!(feed(&format!("añ{question}b\x1b[mc")), "añb\x1b[mc", "{question:?}");
            assert_eq!(feed(&question.repeat(3)), "", "{question:?}");
        }
    }

    #[test]
    fn the_rest_is_not_touched() {
        for text in [
            "hola\r\n",
            "",
            "\x1b[1;31mr\x1b[0m",
            "\x1b[2 q",
            "\x1b[>1u\x1b[<u\x1b[=5;1u\x1b[u",
            "\x1b[>4;2m",
            "\x1b[>4n",
            "\x1b[!p",
            "\x1b[?2026h\x1b[?2026l",
            "\x1b[22;0t\x1b[23;0t",
            "\x1b[3S",
            "\x1b]0;what? ;?\x07",
            "\x1b]2;a;?;b\x1b\\",
            "\x1b]8;;https://a.dev/?q\x1b\\link\x1b]8;;\x1b\\",
            "\x1b]11;#102030\x07",
            "\x1b]52;c;aG9sYQ==\x07",
            "\x1b_Ga=T,f=100;a=q\x1b\\",
            "\x1bPq#0\x07~\x1b\\",
            "\x1b(B\x1b=\x1b7\x1b8\x1bM",
            "\x1b[12\x1b[31m",
            "\x1b\x1b[31m",
            "\x1b",
            "\x1b[",
        ] {
            assert_eq!(feed(text), text);
        }
    }

    #[test]
    fn a_long_string_goes_on_in_the_next_chunks() {
        // Without memory, the middle would look like text and its end, which
        // looks like a question, would be cut.
        for (chunks, last) in [
            (["\x1b]52;c;aaaa", "aa\u{5}aa", "aa\x07"], "\x1b[c!"),
            (["\x1bPqaaaa", "a\x07a\u{5}a", "aa"], "\x1b\\\x1b[6n!"),
        ] {
            let mut filter = Filter::default();
            for chunk in chunks {
                assert_eq!(filter.feed(chunk.as_bytes()), chunk.as_bytes());
            }
            let expected = last.replace("\x1b[c", "").replace("\x1b[6n", "");
            assert_eq!(filter.feed(last.as_bytes()), expected.as_bytes());
        }
    }

    #[test]
    fn follows_the_alternate_screen() {
        let mut filter = Filter::default();
        for (text, alternate) in [
            ("\x1b[?1049h", true),
            ("\x1b[?25l", true),
            ("\x1b[?25;1049l", false),
            ("\x1b[?1047h", true),
            ("\x1bc", false),
            ("\x1b[1049h", false),
        ] {
            filter.feed(text.as_bytes());
            assert_eq!(filter.alternate, alternate, "{text:?}");
        }
    }
}
