//! How agents get to see changes, which may be longer than what they can read.

/// Of what a command gives at once. Agents only see the first 30000 characters
/// of an output.
pub const PART_MAX: usize = 20_000;
/// Of a line. Longer ones are not meant to be read.
const LINE_MAX: usize = 2_000;
/// A shorter excerpt tells nothing.
const EXCERPT_MIN: usize = 300;

const GENERATED: [&str; 20] = [
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "gradle.lockfile",
    "mix.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "package.resolved",
    "packages.lock.json",
    "pipfile.lock",
    "pnpm-lock.yaml",
    "podfile.lock",
    "poetry.lock",
    "pubspec.lock",
    "uv.lock",
    "yarn.lock",
];

/// Whether a program wrote the file, and nobody reads it.
pub fn is_generated(path: &str) -> bool {
    let path = path.to_lowercase();
    let name = path.rsplit('/').next().unwrap_or_default();
    GENERATED.contains(&name)
        || [".min.js", ".min.css", ".js.map", ".css.map"].iter().any(|end| name.ends_with(end))
        || path.split('/').any(|folder| folder == "node_modules")
}

/// Splits a text into parts that can be read at once. If it is the patch of a
/// file, each part says in which lines it starts.
pub fn parts(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut at = None;
    for line in text.lines() {
        let line = short(line);
        if let Some(part) = parts.last().filter(|part| !part.is_empty())
            && part.len() + line.len() > PART_MAX
        {
            let header = at.filter(|_| !line.starts_with("@@ "));
            parts.push(header.map_or_else(String::new, |(old, new)| format!("@@ -{old} +{new} @@\n")));
        }
        if let Some(part) = parts.last_mut() {
            part.push_str(&line);
            part.push('\n');
        }
        at = after(at, &line);
    }
    parts
}

fn short(line: &str) -> String {
    if line.len() <= LINE_MAX {
        return line.to_owned();
    }
    let kept = &line[..line.floor_char_boundary(LINE_MAX)];
    format!("{kept}… (and {} more characters)", line[kept.len()..].chars().count())
}

/// The numbers of the next line, before and after the change.
fn after(at: Option<(usize, usize)>, line: &str) -> Option<(usize, usize)> {
    if let Some(header) = line.strip_prefix("@@ -") {
        // "12,3 +14 @@"
        let start = |text: &str| text.split([',', ' ']).next()?.parse().ok();
        let (old, new) = header.split_once(" +")?;
        return Some((start(old)?, start(new)?));
    }
    let (old, new) = at?;
    Some(match line.as_bytes().first() {
        Some(b'-') => (old + 1, new),
        Some(b'+') => (old, new + 1),
        Some(b'\\') => (old, new),
        _ => (old + 1, new + 1),
    })
}

/// How much of `total` each one gets: the small ones all that they need, and
/// the others the same. None gets a piece that is too small to be of use.
pub fn share(sizes: &[usize], total: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..sizes.len()).collect();
    order.sort_by_key(|i| sizes[*i]);
    let mut shares = vec![0; sizes.len()];
    let mut left = total;
    for (n, i) in order.iter().enumerate() {
        let most = (left / (sizes.len() - n)).max(EXCERPT_MIN);
        let share = sizes[*i].min(most);
        if share > left {
            break;
        }
        shares[*i] = share;
        left -= share;
    }
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_nobody_reads() {
        for path in
            ["Cargo.lock", "web/package-lock.json", "a/Package.resolved", "x.min.js", "node_modules/a/b.js"]
        {
            assert!(is_generated(path), "{path}");
        }
        for path in ["src/lock.rs", "package.json", "a/map.js", "go.mod", "my_node_modules/a.js"] {
            assert!(!is_generated(path), "{path}");
        }
    }

    #[test]
    fn a_short_text_is_a_single_part() {
        assert_eq!(parts("a\nb"), ["a\nb\n"]);
        assert_eq!(parts(""), [""]);
    }

    #[test]
    fn parts_go_on_where_the_last_one_ended() {
        let added: String = (0..3000).map(|n| format!("+line {n:04}\n")).collect();
        let patch = format!("--- a/x\n+++ b/x\n@@ -10,2 +20,3001 @@ fn x\n same\n-old\n{added}");
        let parts = parts(&patch);
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|part| part.len() <= PART_MAX + 100));
        let (header, rest) = parts[1].split_once('\n').unwrap();
        let first = rest.lines().next().unwrap().trim_start_matches("+line ");
        // Line 20 is " same", and 21 the first one that was added.
        assert_eq!(header, format!("@@ -12 +{} @@", 21 + first.parse::<usize>().unwrap()));
        assert_eq!(format!("{}{rest}", parts[0]), patch, "nothing is lost");
    }

    #[test]
    fn endless_lines_are_cut() {
        let text = parts(&format!("+{}", "ñ".repeat(5000)));
        assert!(text[0].len() < LINE_MAX + 50 && text[0].ends_with("more characters)\n"), "{}", text[0]);
    }

    #[test]
    fn the_small_ones_get_all() {
        assert_eq!(share(&[5000, 100, 9000], 4100), [2000, 100, 2000]);
        assert_eq!(share(&[10, 20], 1000), [10, 20]);
        assert_eq!(share(&[], 1000), [0; 0]);
        let many = share(&[1000; 10], 900);
        assert_eq!(many.iter().filter(|share| **share == EXCERPT_MIN).count(), 3, "{many:?}");
        assert_eq!(many.iter().sum::<usize>(), 900);
    }
}
