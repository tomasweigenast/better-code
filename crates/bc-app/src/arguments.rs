//! The arguments of `better-code`, answered before anything starts: no window,
//! no core and no data folder are touched for `--version` or `--help`.

/// What the arguments ask for.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// Open the app.
    Open,
    /// Print this on the standard output and end with success.
    Print(String),
    /// Print this on the standard error and end with a failure.
    Fail(String),
}

const HELP: &str = "better-code: the app that runs Claude Code sessions.\n\
\n\
Usage: better-code [OPTIONS]\n\
\n\
Options:\n\
  -V, --version  Print the version and end\n\
  -h, --help     Print this help and end";

/// Answers the arguments: `--version` and `--help` print and end, and any other
/// option is an error. Arguments that do not begin with `-` are left alone, and
/// so is `-psn_…`, which macOS passes to an app that it launches.
pub fn answer(args: &[String]) -> Answer {
    for arg in args {
        match arg.as_str() {
            "--version" | "-V" => return Answer::Print(format!("better-code {}", env!("CARGO_PKG_VERSION"))),
            "--help" | "-h" => return Answer::Print(HELP.to_owned()),
            option if option.starts_with("-psn_") => {}
            option if option.starts_with('-') => {
                return Answer::Fail(format!("unknown option {option}\n{HELP}"));
            }
            _ => {}
        }
    }
    Answer::Open
}

#[cfg(test)]
mod tests {
    use super::{Answer, answer};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn version_and_help_print_and_end() {
        assert_eq!(
            answer(&args(&["--version"])),
            Answer::Print(format!("better-code {}", env!("CARGO_PKG_VERSION")))
        );
        assert_eq!(answer(&args(&["-V"])), answer(&args(&["--version"])));
        let Answer::Print(help) = answer(&args(&["--help"])) else { panic!("help prints") };
        assert!(help.contains("Usage: better-code"));
        assert_eq!(answer(&args(&["-h"])), answer(&args(&["--help"])));
    }

    #[test]
    fn an_unknown_option_is_an_error() {
        let Answer::Fail(text) = answer(&args(&["--bogus"])) else { panic!("unknown options fail") };
        assert!(text.starts_with("unknown option --bogus"));
        assert!(matches!(answer(&args(&["-x"])), Answer::Fail(_)));
    }

    #[test]
    fn what_the_launch_passes_is_left_alone() {
        assert_eq!(answer(&args(&[])), Answer::Open);
        assert_eq!(answer(&args(&["-psn_0_12345"])), Answer::Open);
        assert_eq!(answer(&args(&["notes.txt"])), Answer::Open);
    }
}
