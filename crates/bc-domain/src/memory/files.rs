//! The files that a memory names: what in its text looks like a path. Whether
//! it exists is for whoever can look.

/// The paths in a text, in order and once each, as they are written. None of
/// them goes up a folder.
pub fn named_files(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for word in text.split(|c: char| c.is_whitespace() || "`\"'()[]{}<>,;|*“”‘’«»".contains(c)) {
        let Some(path) = path(word) else { continue };
        if !out.iter().any(|known| known == path) {
            out.push(path.to_owned());
        }
    }
    out
}

fn path(word: &str) -> Option<&str> {
    // With a line, like `src/lib.rs:12` or `src/lib.rs#L12`.
    let word = word.split(['#', ':']).next().unwrap_or_default();
    let word = word.trim_end_matches(['.', '!', '?', '…']);
    let word = word.strip_prefix("./").unwrap_or(word);
    let named = word.contains('/') || word.contains('.') || is_known_name(word);
    (named && word.split('/').all(|part| part != "..") && !word.ends_with('/')).then_some(word)
}

/// `Makefile`, `Dockerfile`...
fn is_known_name(word: &str) -> bool {
    word.ends_with("file") && word.starts_with(|c: char| c.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_found_as_they_are_written_in_prose() {
        let text = "See `src/db/mod.rs:12`, (docs/api.md#L3) and ./Cargo.toml. The Makefile runs it; src/db/mod.rs too.";
        assert_eq!(named_files(text), ["src/db/mod.rs", "docs/api.md", "Cargo.toml", "Makefile"]);
    }

    #[test]
    fn what_goes_up_or_is_a_folder_or_a_word_is_not_one() {
        assert!(
            named_files("../secret.txt a/../../b.rs src/ profile word … . https://x.dev/a.rs").is_empty()
        );
    }
}
