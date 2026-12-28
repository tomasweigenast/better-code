//! Notices when an agent hangs or runs out of usage.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use bc_proto::What;
use regex::Regex;

use crate::transcript::head;

/// How long an agent must be silent after a usage limit message: one that goes
/// on only quoted it.
const GRACE: Duration = Duration::from_secs(45);
/// What comes this close to the message is part of it.
const SAME_MESSAGE: Duration = Duration::from_secs(2);
/// A tool call that runs says nothing. This long more than the idle time, if it
/// does not say how long it may take.
const CALL: Duration = Duration::from_secs(10 * 60);
/// No call gets more, whatever it says.
const CALL_MAX: Duration = Duration::from_secs(2 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// It said nothing for too long.
    Stalled,
    /// Its account ran out of usage, or was rate limited.
    UsageLimit,
}

/// The first line about a usage or rate limit.
pub(crate) fn usage_limit(text: &str) -> Option<String> {
    static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)usage limit|hit your (usage )?limit|rate.?limit(ed| exceeded|_error)|",
            r"quota (exceeded|exhausted)|exceeded your (current )?quota|too many requests|",
            r"\b429\b|resource.?exhausted",
        ))
        .expect("a valid expression")
    });
    let line = text.lines().find(|line| LIMIT.is_match(line))?.trim();
    Some(if line.len() <= 200 { line.to_owned() } else { format!("{}…", head(line, 197)) })
}

pub(crate) struct Watch {
    idle: Option<Duration>,
    grace: Duration,
    last: Instant,
    /// A usage limit message, and when it came.
    limit: Option<(String, Instant)>,
    /// Requests that wait for the user, not for the agent.
    pub waiting: usize,
    /// Whether it waits for something that it left running, which has a limit of its own.
    held: bool,
    /// The tool calls without a result, with how long each one may take.
    calls: HashMap<String, Duration>,
}

impl Watch {
    pub fn new(idle: Option<Duration>, now: Instant) -> Self {
        let grace = idle.map_or(GRACE, |idle| idle.min(GRACE));
        Self { idle, grace, last: now, limit: None, waiting: 0, held: false, calls: HashMap::new() }
    }

    /// The agent did something.
    pub fn saw(&mut self, what: &What, now: Instant) {
        self.last = now;
        match what {
            // Without an id, its end can't be told.
            What::Tool { id, .. } if !id.is_empty() => {
                self.calls.insert(id.clone(), CALL);
            }
            What::ToolResult { id, .. } => {
                self.calls.remove(id);
            }
            _ => {}
        }
        // The limits that agents talk about or find in files are not theirs.
        let limit = match what {
            What::Output { text } => usage_limit(text),
            _ => None,
        };
        if let Some(line) = limit {
            self.limit = Some((line, now));
        } else if self.limit.as_ref().is_some_and(|(_, at)| now > *at + SAME_MESSAGE) {
            self.limit = None;
        }
    }

    /// How long the call `id` may take, as it says itself.
    pub fn allow(&mut self, id: &str, limit: Duration) {
        if let Some(call) = self.calls.get_mut(id) {
            *call = limit.min(CALL_MAX);
        }
    }

    /// Its silence counts again from when it does not wait any more.
    pub fn hold(&mut self, held: bool, now: Instant) {
        if self.held && !held {
            self.last = now;
        }
        self.held = held;
    }

    /// It was silent until then because it waited for the user. False if that is
    /// older than what it did last.
    pub fn waited(&mut self, until: Option<Instant>) -> bool {
        let later = until.filter(|until| *until > self.last);
        self.last = later.unwrap_or(self.last);
        later.is_some()
    }

    /// When to ask for the [`Watch::verdict`], if nothing happens.
    pub fn deadline(&self) -> Option<Instant> {
        // A call that hangs does not keep it for ever: it has a limit too.
        let call = self.calls.values().max().copied().unwrap_or_default();
        let idle = self.idle.map(|idle| idle.saturating_add(call));
        let silence = if self.limit.is_some() { Some(self.grace) } else { idle };
        silence.filter(|_| self.waiting == 0 && !self.held).and_then(|silence| self.last.checked_add(silence))
    }

    /// Why it should be stopped, if it should.
    pub fn verdict(&self, now: Instant) -> Option<(Reason, String)> {
        if self.deadline().is_none_or(|deadline| now < deadline) {
            return None;
        }
        Some(match &self.limit {
            Some((line, _)) => (Reason::UsageLimit, line.clone()),
            None => {
                let running = if self.calls.is_empty() { "" } else { ", with a tool call running" };
                (Reason::Stalled, format!("no output for {}{running}", human(now - self.last)))
            }
        })
    }
}

pub(crate) fn human(duration: Duration) -> String {
    match duration.as_secs() {
        seconds @ 0..60 => format!("{seconds} s"),
        seconds => format!("{} min", seconds / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn output(text: &str) -> What {
        What::Output { text: text.into() }
    }

    #[test]
    fn recognizes_usage_limits() {
        for text in [
            "Claude AI usage limit reached, resets at 5pm",
            "You've hit your limit",
            "Error: 429 Too Many Requests",
            r#"{"type":"rate_limit_error"}"#,
            "RESOURCE_EXHAUSTED",
            "Rate-limited",
            "you exceeded your current quota",
        ] {
            assert!(usage_limit(text).is_some(), "{text}");
        }
        for text in ["", "line 4290", "the speed limit", "limit 10"] {
            assert_eq!(usage_limit(text), None, "{text}");
        }
        assert_eq!(usage_limit("a\n  usage limit: x \nb").as_deref(), Some("usage limit: x"));
        assert!(usage_limit(&format!("429 {}", "ñ".repeat(500))).unwrap().len() <= 200);
    }

    #[test]
    fn silence_is_a_stall() {
        let start = Instant::now();
        let mut watch = Watch::new(Some(s(600)), start);
        assert_eq!(watch.verdict(start + s(599)), None);
        watch.saw(&output("working"), start + s(300));
        assert_eq!(watch.verdict(start + s(899)), None);
        assert_eq!(watch.verdict(start + s(900)), Some((Reason::Stalled, "no output for 10 min".into())));
        for never in [None, Some(Duration::MAX)] {
            assert_eq!(Watch::new(never, start).verdict(start + s(100_000)), None);
        }
    }

    #[test]
    fn a_limit_needs_less_silence() {
        let start = Instant::now();
        for idle in [None, Some(s(600))] {
            let mut watch = Watch::new(idle, start);
            watch.saw(&output("usage limit reached"), start);
            watch.saw(&output("resets at 5pm"), start + s(1));
            assert_eq!(watch.verdict(start + s(45)), None);
            assert_eq!(
                watch.verdict(start + s(46)),
                Some((Reason::UsageLimit, "usage limit reached".into()))
            );
        }
    }

    #[test]
    fn who_goes_on_working_only_quoted_the_limit() {
        let start = Instant::now();
        let mut watch = Watch::new(None, start);
        watch.saw(&output("the API returns 429"), start);
        watch.saw(&output("working"), start + s(10));
        assert_eq!(watch.verdict(start + s(1000)), None);
        // Neither do its own words nor what it reads count.
        watch.saw(&What::Text { text: "429".into() }, start);
        watch.saw(&What::ToolResult { id: "".into(), output: "429".into(), error: true }, start);
        assert_eq!(watch.verdict(start + s(1000)), None);
    }

    #[test]
    fn waiting_for_the_background_is_not_a_stall() {
        let start = Instant::now();
        let mut watch = Watch::new(Some(s(10)), start);
        watch.hold(true, start);
        assert_eq!((watch.deadline(), watch.verdict(start + s(100))), (None, None));
        watch.hold(false, start + s(100));
        assert_eq!(watch.verdict(start + s(105)), None, "it counts from there");
        assert!(watch.verdict(start + s(110)).is_some());
    }

    #[test]
    fn a_tool_call_that_runs_is_not_silence() {
        let start = Instant::now();
        let call = |id: &str| What::Tool {
            id: id.into(),
            name: "Bash".into(),
            summary: String::new(),
            input: String::new(),
        };
        let result = |id: &str| What::ToolResult { id: id.into(), output: String::new(), error: false };
        let mut watch = Watch::new(Some(s(600)), start);
        watch.saw(&call("a"), start);
        assert_eq!(watch.verdict(start + s(1199)), None);
        let detail = "no output for 20 min, with a tool call running";
        assert_eq!(watch.verdict(start + s(1200)), Some((Reason::Stalled, detail.into())));
        // As long as it says, and the longest of those that run.
        watch.allow("a", s(30));
        assert_eq!(watch.deadline(), Some(start + s(630)));
        watch.saw(&call("b"), start);
        assert_eq!(watch.deadline(), Some(start + s(1200)));
        watch.allow("b", Duration::MAX);
        assert_eq!(watch.deadline(), Some(start + CALL_MAX + s(600)));
        watch.saw(&result("b"), start);
        watch.saw(&result("a"), start + s(100));
        assert_eq!(watch.deadline(), Some(start + s(700)), "the idle time alone again");
        // One whose end can't be told changes nothing.
        watch.saw(&call(""), start + s(100));
        assert_eq!(watch.deadline(), Some(start + s(700)));
        let mut never = Watch::new(None, start);
        never.saw(&call("a"), start);
        assert_eq!(never.deadline(), None);
    }

    #[test]
    fn waiting_for_the_user_is_not_a_stall() {
        let start = Instant::now();
        let mut watch = Watch::new(Some(s(10)), start);
        watch.waiting = 1;
        assert_eq!((watch.deadline(), watch.verdict(start + s(100))), (None, None));
        watch.waiting = 0;
        assert!(watch.verdict(start + s(100)).is_some());
        // Its silence counts from the answer.
        assert!(!watch.waited(None) && !watch.waited(Some(start)));
        assert!(watch.waited(Some(start + s(95))));
        assert_eq!(watch.verdict(start + s(100)), None);
        assert!(watch.verdict(start + s(105)).is_some());
    }
}
