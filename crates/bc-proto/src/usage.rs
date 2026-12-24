//! What the work costs.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Sub};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Millis, PlanId, ProjectId};

/// Dollars, as Claude Code estimates them. A whole number of billionths, so
/// that a sum is exactly the sum of its parts; a plain number in JSON.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Usd(pub i64);

const NANOS: f64 = 1e9;

impl Usd {
    /// `None` if it is not an amount: negative, or not a number.
    pub fn from_dollars(dollars: f64) -> Option<Self> {
        let nanos = dollars * NANOS;
        (nanos >= 0. && nanos < i64::MAX as f64).then(|| Self(nanos.round() as i64))
    }

    pub fn dollars(self) -> f64 {
        self.0 as f64 / NANOS
    }
}

/// `$1.23`, or `<$0.01` for what would look free.
impl fmt::Display for Usd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 > 0 && self.dollars() < 0.005 {
            return f.write_str("<$0.01");
        }
        write!(f, "${:.2}", self.dollars())
    }
}

impl Add for Usd {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }
}

impl Sub for Usd {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }
}

impl AddAssign for Usd {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sum for Usd {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), Add::add)
    }
}

impl Serialize for Usd {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_f64(self.dollars())
    }
}

impl<'de> Deserialize<'de> for Usd {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let dollars = f64::deserialize(from)?;
        Self::from_dollars(dollars).ok_or_else(|| serde::de::Error::custom("not an amount of money"))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    pub fn total(self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

impl Add for Tokens {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            input: self.input + other.input,
            output: self.output + other.output,
            cache_read: self.cache_read + other.cache_read,
            cache_write: self.cache_write + other.cache_write,
        }
    }
}

/// What some work used. Not all backends say it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// `None`: nobody said it, which is not the same as nothing.
    pub cost: Option<Usd>,
    pub tokens: Option<Tokens>,
    /// How many runs of agents ended without saying their cost, so `cost` is
    /// without them.
    pub unknown: u32,
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl Add for Usage {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        fn sum<T: Add<Output = T>>(a: Option<T>, b: Option<T>) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            }
        }
        Self {
            cost: sum(self.cost, other.cost),
            tokens: sum(self.tokens, other.tokens),
            unknown: self.unknown + other.unknown,
        }
    }
}

impl Sum for Usage {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), Add::add)
    }
}

/// What the rows of a report are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageBy {
    /// Of the user's calendar. The last one first; the others start with the
    /// one that costs most.
    #[default]
    Day,
    Project,
    Plan,
    Stage,
    Task,
    Session,
    Agent,
    Role,
    Model,
    /// Of better-code.
    Version,
}

/// What to look at: all of it, if nothing is set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageFilter {
    pub project: Option<ProjectId>,
    pub plan: Option<PlanId>,
    pub since: Option<Millis>,
    /// Without this moment.
    pub until: Option<Millis>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    pub rows: Vec<UsageRow>,
    /// The sum of the rows.
    pub total: Usage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    /// The day as `2026-12-23`, or the id of what it is. `None` is for the work
    /// that has none, or whose own was removed.
    pub key: Option<String>,
    /// How to call it.
    pub label: String,
    pub usage: Usage,
    /// Only by role and by version, if any of its checks ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<CheckCounts>,
}

/// What came out of the checks of the workflow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckCounts {
    pub runs: u32,
    /// Those that found something to fix.
    pub failed: u32,
    /// The tasks and stages that were checked.
    pub tasks: u32,
    /// The times that those went back to be corrected, all together.
    pub rounds: u32,
    /// Files that changed and a review did not open.
    pub unread: u32,
    /// Commands that a check was not allowed to run.
    pub denied: u32,
}

impl CheckCounts {
    pub fn rounds_per_task(self) -> f64 {
        f64::from(self.rounds) / f64::from(self.tasks.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_survives_json_and_adds_up() {
        let all: Vec<_> = (1..2000).map(|n| Usd::from_dollars(n as f64 * 0.000_123_457).unwrap()).collect();
        let text = serde_json::to_string(&all).unwrap();
        let back: Vec<Usd> = serde_json::from_str(&text).unwrap();
        assert_eq!(back, all);
        assert_eq!(serde_json::to_string(&Usd(1_500_000_000)).unwrap(), "1.5");
        assert_eq!(back.iter().copied().sum::<Usd>().0, all.iter().map(|usd| usd.0).sum::<i64>());
        for wrong in ["-1", "1e300"] {
            assert!(serde_json::from_str::<Usd>(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn money_that_would_look_free() {
        let shown = |dollars| Usd::from_dollars(dollars).unwrap().to_string();
        assert_eq!(
            [shown(0.), shown(0.004), shown(0.006), shown(12.345)],
            ["$0.00", "<$0.01", "$0.01", "$12.35"]
        );
    }

    #[test]
    fn unknown_is_not_nothing() {
        let known = Usage { cost: Some(Usd(5)), tokens: None, unknown: 0 };
        let silent = Usage { unknown: 1, ..Usage::default() };
        assert_eq!([silent, silent].into_iter().sum::<Usage>().cost, None);
        assert_eq!(known + silent + known, Usage { cost: Some(Usd(10)), tokens: None, unknown: 1 });
    }
}
