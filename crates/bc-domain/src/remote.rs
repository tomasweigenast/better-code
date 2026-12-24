//! What a text means when it is written far from the terminal, where Claude
//! Code gives some first characters another meaning.

/// Whether a reader can't see `c`: it does not hide the character after it.
pub fn unseen(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{AD}'
                | '\u{34F}'
                | '\u{61C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// Nothing that can be seen.
    Empty,
    Text,
    /// Starts with `/`: the name after it, and the rest.
    Slash {
        name: &'a str,
        rest: &'a str,
    },
    /// Starts with `!`: it would run in a terminal.
    Shell,
}

pub fn read(text: &str) -> Line<'_> {
    let seen = text.trim_matches(unseen);
    if seen.is_empty() {
        return Line::Empty;
    }
    if seen.starts_with('!') {
        return Line::Shell;
    }
    let Some(command) = seen.strip_prefix('/') else { return Line::Text };
    let end = command.find(unseen).unwrap_or(command.len());
    let (name, rest) = command.split_at(end);
    Line::Slash { name, rest: rest.trim_matches(unseen) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_seen_does_not_hide_the_first_character() {
        for before in ["", " ", "\n\t", "\u{200B}", "\u{FEFF} \u{2060}", "\u{0}", "\u{2800}", "\u{E0020}"] {
            assert_eq!(read(&format!("{before}!ls")), Line::Shell, "{before:?}");
            let clear = Line::Slash { name: "clear", rest: "" };
            assert_eq!(read(&format!("{before}/clear")), clear, "{before:?}");
        }
    }

    #[test]
    fn a_command_has_a_name_and_the_rest() {
        assert_eq!(read("/compact  keep it "), Line::Slash { name: "compact", rest: "keep it" });
        assert_eq!(read("/compact\u{200B}x"), Line::Slash { name: "compact", rest: "x" });
        assert_eq!(read("ls /tmp; !x"), Line::Text);
        assert_eq!(read(" \u{200B}\n"), Line::Empty);
    }
}
