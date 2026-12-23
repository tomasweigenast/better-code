//! What Claude Code exports by OpenTelemetry (OTLP/HTTP JSON), read without any
//! I/O. The receiver that gets the bytes is in the core.
//!
//! Only what better-code uses is read: cost and token counters, tool decisions
//! and API errors. Everything else is skipped, as are the traces.

use std::collections::BTreeMap;

use serde_json::Value;

/// Something that one data point or log record says.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// `bc.session_id`, which better-code sets on the sessions it starts.
    pub session: Option<String>,
    /// Claude Code's own id of the conversation, for the others.
    pub claude_session: Option<String>,
    /// `bc.run`: which process of the session it comes from.
    pub run: Option<u64>,
    pub model: Option<String>,
    pub signal: Signal,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// Dollars. Cumulative: the running total of the process, not what it
    /// added since the last point.
    Cost {
        dollars: f64,
        cumulative: bool,
    },
    Tokens {
        kind: TokenKind,
        count: f64,
        cumulative: bool,
    },
    ToolDecision {
        tool: String,
        decision: String,
        source: String,
    },
    ApiError {
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Input,
    Output,
    CacheRead,
    CacheCreation,
}

/// The data points of `/v1/metrics`. Other metrics are skipped.
pub fn metrics(body: &[u8]) -> Result<Vec<Sample>, String> {
    let root = object(body)?;
    let mut samples = vec![];
    for resource in array(&root["resourceMetrics"]) {
        let resource_attributes = attributes(&resource["resource"]["attributes"]);
        for scope in array(&resource["scopeMetrics"]) {
            for metric in array(&scope["metrics"]) {
                let name = text(&metric["name"]);
                let (points, cumulative) = match (metric.get("sum"), metric.get("gauge")) {
                    (Some(sum), _) => (&sum["dataPoints"], sum["aggregationTemporality"] == 2),
                    (None, Some(gauge)) => (&gauge["dataPoints"], true),
                    (None, None) => continue,
                };
                for point in array(points) {
                    let mut attrs = resource_attributes.clone();
                    attrs.extend(attributes(&point["attributes"]));
                    let Some(value) = number(point) else { continue };
                    let signal = match name.as_str() {
                        "claude_code.cost.usage" => Signal::Cost { dollars: value, cumulative },
                        "claude_code.token.usage" => {
                            let kind = match attrs.get("type").map(String::as_str) {
                                Some("input") => TokenKind::Input,
                                Some("output") => TokenKind::Output,
                                Some("cacheRead") => TokenKind::CacheRead,
                                Some("cacheCreation") => TokenKind::CacheCreation,
                                _ => continue,
                            };
                            Signal::Tokens { kind, count: value, cumulative }
                        }
                        _ => continue,
                    };
                    samples.push(sample(&attrs, signal));
                }
            }
        }
    }
    Ok(samples)
}

/// The log records that say a tool decision or an API error. Others are skipped.
pub fn logs(body: &[u8]) -> Result<Vec<Sample>, String> {
    let root = object(body)?;
    let mut samples = vec![];
    for resource in array(&root["resourceLogs"]) {
        let resource_attributes = attributes(&resource["resource"]["attributes"]);
        for scope in array(&resource["scopeLogs"]) {
            for record in array(&scope["logRecords"]) {
                let mut attrs = resource_attributes.clone();
                attrs.extend(attributes(&record["attributes"]));
                let name = match attrs.get("event.name") {
                    Some(name) => name.clone(),
                    None => text(&record["body"]["stringValue"]),
                };
                let signal = match name.trim_start_matches("claude_code.") {
                    "tool_decision" => Signal::ToolDecision {
                        tool: attrs.get("tool_name").cloned().unwrap_or_default(),
                        decision: attrs.get("decision").cloned().unwrap_or_default(),
                        source: attrs.get("source").cloned().unwrap_or_default(),
                    },
                    "api_error" => Signal::ApiError { message: api_error(&attrs) },
                    _ => continue,
                };
                samples.push(sample(&attrs, signal));
            }
        }
    }
    Ok(samples)
}

/// What an API error says, with its status if it has one.
fn api_error(attrs: &BTreeMap<String, String>) -> String {
    let mut message = attrs.get("error").filter(|e| !e.is_empty()).cloned().unwrap_or("API error".into());
    if let Some(status) = attrs.get("status_code").filter(|s| !s.is_empty() && *s != "undefined") {
        message.push_str(&format!(" (status {status})"));
    }
    message
}

fn sample(attrs: &BTreeMap<String, String>, signal: Signal) -> Sample {
    Sample {
        session: attrs.get("bc.session_id").filter(|s| !s.is_empty()).cloned(),
        claude_session: attrs.get("session.id").filter(|s| !s.is_empty()).cloned(),
        run: attrs.get("bc.run").and_then(|run| run.parse().ok()),
        model: attrs.get("model").filter(|m| !m.is_empty()).cloned(),
        signal,
    }
}

fn object(body: &[u8]) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(body).map_err(|e| format!("not JSON: {e}"))?;
    if value.is_object() { Ok(value) } else { Err("not an OTLP request".into()) }
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A string, or a number written as one, as OTLP writes int64 values.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

/// The attributes of a list of key-values, whatever their type.
fn attributes(list: &Value) -> BTreeMap<String, String> {
    let mut attrs = BTreeMap::new();
    for item in array(list) {
        let Some(key) = item["key"].as_str() else { continue };
        let value = &item["value"];
        let found = ["stringValue", "intValue", "doubleValue", "boolValue"]
            .iter()
            .find(|kind| !value[**kind].is_null())
            .map(|kind| text(&value[*kind]));
        if let Some(found) = found {
            attrs.insert(key.to_owned(), found);
        }
    }
    attrs
}

/// The value of a data point: `asDouble`, or `asInt`, which may be a string.
fn number(point: &Value) -> Option<f64> {
    match (&point["asDouble"], &point["asInt"]) {
        (Value::Number(double), _) => double.as_f64(),
        (_, int @ (Value::String(_) | Value::Number(_))) => text(int).parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const METRICS: &str = r#"{"resourceMetrics":[{"resource":{"attributes":[{"key":"bc.session_id","value":{"stringValue":"s1"}},{"key":"bc.run","value":{"intValue":"7"}}]},
"scopeMetrics":[{"metrics":[
{"name":"claude_code.cost.usage","sum":{"aggregationTemporality":1,"dataPoints":[{"asDouble":0.25,"attributes":[{"key":"model","value":{"stringValue":"x"}}]}]}},
{"name":"claude_code.token.usage","sum":{"aggregationTemporality":2,"dataPoints":[
 {"asInt":"120","attributes":[{"key":"type","value":{"stringValue":"input"}}]},
 {"asInt":"30","attributes":[{"key":"type","value":{"stringValue":"output"}}]},
 {"asInt":"999","attributes":[{"key":"type","value":{"stringValue":"cacheRead"}}]},
 {"asInt":"5","attributes":[{"key":"type","value":{"stringValue":"bogus"}}]}]}},
{"name":"claude_code.lines_of_code.count","sum":{"dataPoints":[{"asInt":"3"}]}}]}]}]}"#;

    fn cost(dollars: f64, cumulative: bool) -> Signal {
        Signal::Cost { dollars, cumulative }
    }

    #[test]
    fn metrics_say_cost_and_tokens_by_session_and_run() {
        let samples = metrics(METRICS.as_bytes()).unwrap();
        let got: Vec<_> = samples.iter().map(|s| (s.signal.clone(), s.session.clone(), s.run)).collect();
        assert_eq!(
            got,
            [
                (cost(0.25, false), Some("s1".into()), Some(7)),
                (
                    Signal::Tokens { kind: TokenKind::Input, count: 120., cumulative: true },
                    Some("s1".into()),
                    Some(7)
                ),
                (
                    Signal::Tokens { kind: TokenKind::Output, count: 30., cumulative: true },
                    Some("s1".into()),
                    Some(7)
                ),
                (
                    Signal::Tokens { kind: TokenKind::CacheRead, count: 999., cumulative: true },
                    Some("s1".into()),
                    Some(7)
                ),
            ]
        );
        assert_eq!(samples[0].model.as_deref(), Some("x"));
    }

    #[test]
    fn gauges_are_cumulative_and_wrong_bodies_are_refused() {
        let body = r#"{"resourceMetrics":[{"scopeMetrics":[{"metrics":[{"name":"claude_code.cost.usage",
            "gauge":{"dataPoints":[{"asDouble":1.5,"attributes":[{"key":"session.id","value":{"stringValue":"c"}}]}]}}]}]}]}"#;
        let samples = metrics(body.as_bytes()).unwrap();
        assert_eq!(samples[0].signal, cost(1.5, true));
        assert_eq!(samples[0].claude_session.as_deref(), Some("c"));
        assert!(metrics(b"{nope").is_err());
        assert!(metrics(b"[]").is_err());
    }

    #[test]
    fn logs_say_decisions_and_errors_only() {
        let body = r#"{"resourceLogs":[{"resource":{"attributes":[]},"scopeLogs":[{"logRecords":[
{"body":{"stringValue":"claude_code.tool_decision"},"attributes":[
 {"key":"session.id","value":{"stringValue":"claude-1"}},
 {"key":"event.name","value":{"stringValue":"tool_decision"}},
 {"key":"tool_name","value":{"stringValue":"Bash"}},
 {"key":"decision","value":{"stringValue":"accept"}},
 {"key":"source","value":{"stringValue":"config"}}]},
{"body":{"stringValue":"claude_code.api_error"},"attributes":[
 {"key":"session.id","value":{"stringValue":"claude-1"}},
 {"key":"error","value":{"stringValue":"rate limited"}},
 {"key":"status_code","value":{"stringValue":"429"}}]},
{"body":{"stringValue":"claude_code.user_prompt"},"attributes":[{"key":"session.id","value":{"stringValue":"claude-1"}}]},
{"body":{"stringValue":"claude_code.api_error"},"attributes":[{"key":"status_code","value":{"stringValue":"undefined"}}]}
]}]}]}"#;
        let samples = logs(body.as_bytes()).unwrap();
        let got: Vec<_> = samples.iter().map(|s| (s.signal.clone(), s.claude_session.clone())).collect();
        assert_eq!(
            got,
            [
                (
                    Signal::ToolDecision {
                        tool: "Bash".into(),
                        decision: "accept".into(),
                        source: "config".into()
                    },
                    Some("claude-1".into())
                ),
                (Signal::ApiError { message: "rate limited (status 429)".into() }, Some("claude-1".into())),
                (Signal::ApiError { message: "API error".into() }, None),
            ]
        );
    }

    #[test]
    fn values_of_any_type_and_numbers_as_strings() {
        let attrs = attributes(&serde_json::json!([
            {"key": "a", "value": {"intValue": 3}},
            {"key": "b", "value": {"boolValue": false}},
            {"key": "c", "value": {}},
        ]));
        assert_eq!(attrs.get("a").map(String::as_str), Some("3"));
        assert_eq!(attrs.get("b").map(String::as_str), Some("false"));
        assert!(!attrs.contains_key("c"));
    }
}
