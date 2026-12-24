//! A notice when a newer release of better-code is out. At most once a day,
//! and only if the user keeps the setting on. Nothing is downloaded or sent
//! about the user: one request to the public API, from `/usr/bin/curl`
//! without cookies or configuration.

use std::cmp::Ordering;
use std::process::{Command, Stdio};
use std::sync::Arc;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const LATEST_URL: &str = "https://api.github.com/repos/tomasweigenast/better-code/releases/latest";
/// Where a release page is, the only links that the app opens.
const RELEASES: &str = "https://github.com/tomasweigenast/better-code/releases/";
/// The same, for the tests of the app.
#[cfg(test)]
pub const RELEASES_FOR_TESTS: &str = RELEASES;
/// Once a day.
pub const EVERY_SECS: u64 = 24 * 60 * 60;

/// A version: `1.2.3` or `1.2.3-rc.1`. A pre-release is older than its release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    numbers: [u64; 3],
    pre: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let valid = text.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        if !valid || text.is_empty() || text.len() > 64 {
            return None;
        }
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_owned())),
            Some(_) => return None,
            None => (text, None),
        };
        let parts: Vec<u64> = core.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        let numbers: [u64; 3] = parts.try_into().ok()?;
        Some(Self { numbers, pre })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.numbers.cmp(&other.numbers).then_with(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            // A release comes after its pre-releases.
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        })
    }
}

/// A release that is newer than this app, checked and safe to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
}

/// Whether a URL is a release page of this project: the only links opened.
pub fn is_release_page(url: &str) -> bool {
    url.len() < 300
        && url.starts_with(RELEASES)
        && url[RELEASES.len()..].chars().all(|c| c.is_ascii_alphanumeric() || "._~/-%".contains(c))
}

/// Reads the answer of the API. Anything unexpected is no release at all: a
/// wrong tag or a link that is not a release page of this project is ignored.
pub fn parse_release(body: &str) -> Option<(Version, Release)> {
    let value: Value = serde_json::from_str(body).ok()?;
    if value.get("draft").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let tag = value.get("tag_name")?.as_str()?;
    let version = Version::parse(tag)?;
    let url = value.get("html_url")?.as_str()?;
    if !is_release_page(url) {
        return None;
    }
    let release = Release { version: tag.trim_start_matches('v').to_owned(), url: url.to_owned() };
    Some((version, release))
}

/// Whether the latest release is newer than the version of this app.
pub fn newer(latest: &Version, ours: &str) -> bool {
    Version::parse(ours).is_some_and(|ours| *latest > ours)
}

/// What is kept between runs, in the UI state of the core.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Saved {
    /// Seconds since the epoch of the last check.
    pub checked: u64,
    /// The version that the user dismissed.
    pub dismissed: Option<String>,
}

pub fn due(saved: &Saved, now: u64) -> bool {
    now.saturating_sub(saved.checked) >= EVERY_SECS
}

/// Asks the public API for the latest release. Fails quietly in the caller.
pub fn fetch() -> Result<String> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "-sS",
            "-f",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "10",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: better-code",
            LATEST_URL,
        ])
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        bail!("the release could not be asked for");
    }
    Ok(String::from_utf8(out.stdout)?)
}

/// The demo's answer, without a network: a newer release only when the demo
/// asks for it with BC_DEMO_UPDATE.
#[cfg(feature = "driver")]
pub fn demo_fetch() -> Result<String> {
    // BC_DEMO_UPDATE names the version of the release; "1" is 1.0.0.
    let Some(version) = std::env::var("BC_DEMO_UPDATE").ok() else { bail!("the demo has no network") };
    let version = if version == "1" { "1.0.0".to_owned() } else { version };
    let tag = format!("v{version}");
    let page = format!("{RELEASES}tag/{tag}");
    Ok(serde_json::json!({ "tag_name": tag, "html_url": page, "draft": false }).to_string())
}

/// How the release is asked for. The app uses [`fetch`]; tests put their own.
#[derive(Clone)]
pub struct Fetcher(pub Arc<dyn Fn() -> Result<String> + Send + Sync>);

impl gpui_kit::Global for Fetcher {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_pre_releases_first() {
        let v = |t| Version::parse(t).unwrap();
        assert!(v("1.0.0-rc.1") < v("1.0.0"));
        assert!(v("1.0.0-rc.1") < v("1.0.0-rc.2"));
        assert!(v("0.25.1") < v("1.0.0-rc.1"));
        assert!(v("v1.10.0") > v("1.9.9"));
        for bad in ["", "1.0", "1.0.0.0", "1.x.0", "1.0.0-", "../1.0.0", "1.0.0 x", "a.b.c"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_public_release_older_than_ours_is_not_news() {
        assert!(!newer(&Version::parse("0.25.1").unwrap(), "1.0.0-rc.1"));
        assert!(newer(&Version::parse("1.0.0").unwrap(), "1.0.0-rc.1"));
        assert!(!newer(&Version::parse("1.0.0").unwrap(), "1.0.0"));
    }

    fn body(tag: &str, url: &str, draft: bool) -> String {
        format!(r#"{{"tag_name":"{tag}","html_url":"{url}","draft":{draft}}}"#)
    }

    #[test]
    fn only_checked_releases_of_this_project_are_taken() {
        let page = "https://github.com/tomasweigenast/better-code/releases/tag/v1.0.0";
        let (version, release) = parse_release(&body("v1.0.0", page, false)).unwrap();
        assert_eq!(version, Version::parse("1.0.0").unwrap());
        assert_eq!(release.version, "1.0.0");
        assert_eq!(release.url, page);
        assert!(parse_release(&body("v1.0.0", page, true)).is_none());
        assert!(parse_release(&body("nope", page, false)).is_none());
        assert!(parse_release(&body("v1.0.0", "https://evil.example/x", false)).is_none());
        assert!(
            parse_release(&body("v1.0.0", "http://github.com/tomasweigenast/better-code/releases/x", false))
                .is_none()
        );
        assert!(parse_release(&body("v1.0.0", &format!("{RELEASES}a\"b"), false)).is_none());
        assert!(parse_release("not json").is_none());
    }

    #[test]
    fn once_a_day() {
        let saved = Saved { checked: 1_000, dismissed: None };
        assert!(!due(&saved, 1_000 + EVERY_SECS - 1));
        assert!(due(&saved, 1_000 + EVERY_SECS));
    }
}
