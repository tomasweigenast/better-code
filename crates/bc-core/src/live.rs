//! What a session is doing, from what Claude Code reports. Pure.

use bc_proto::{Activity, Live, Millis, Permission};
use serde::Deserialize;
use serde_json::Value;

/// The fields used of hook payloads.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Payload {
    tool_name: String,
    tool_input: Value,
    message: String,
    notification_type: String,
    last_assistant_message: String,
}

/// Statuses that a task of the Stop input may still have after it ended.
const ENDED: [&str; 6] = ["completed", "failed", "killed", "stopped", "cancelled", "canceled"];

/// What background work of the session is still running, as the Stop hook
/// lists it: the description of each task, or its id if it has none. Without
/// the list (older Claude Code versions), it is empty.
pub fn background_tasks(payload: &Value) -> Vec<String> {
    let tasks = payload.get("background_tasks").and_then(Value::as_array);
    let running = tasks.into_iter().flatten().filter(|task| {
        !task["status"].as_str().is_some_and(|status| ENDED.contains(&status.to_ascii_lowercase().as_str()))
    });
    running
        .filter_map(|task| task["description"].as_str().or(task["id"].as_str()))
        .filter(|text| !text.trim().is_empty())
        .map(|text| clip(text.trim(), 120))
        .collect()
}

/// Applies a hook event.
pub fn hook(live: &mut Live, event: &str, payload: &Value, now: Millis) {
    let p = Payload::deserialize(payload).unwrap_or_default();
    match event {
        "SessionStart" => enter(live, Activity::Idle, now),
        "SessionEnd" => enter(live, Activity::Idle, now),
        "UserPromptSubmit" => {
            enter(live, Activity::Working, now);
            live.message = None;
        }
        "PreToolUse" | "PermissionRequest" if p.tool_name == "AskUserQuestion" => {
            wait(live, true, now);
            let question = p.tool_input.pointer("/questions/0/question").and_then(Value::as_str);
            live.message = Some(clip(question.unwrap_or("Claude has a question"), 300));
        }
        "PreToolUse" => {
            enter(live, Activity::Working, now);
            live.tool = Some(tool(&p.tool_name, &p.tool_input));
        }
        "PostToolUse" => enter(live, Activity::Working, now),
        "Notification" => match p.notification_type.as_str() {
            // The reminder of a turn that waits for background work says nothing new.
            "idle_prompt" if live.state == Activity::Background => {}
            "idle_prompt" => {
                // Keeps the answer of the turn that ended, if it is there, and
                // that the user saw it: this only reminds of the same turn.
                let message = live.message.take();
                enter(live, Activity::Waiting, now);
                live.message = message.or(some(clip(&p.message, 300)));
            }
            // Already known, with details, if PermissionRequest came first.
            "permission_prompt" if live.permission.is_none() => {
                enter(live, Activity::Permission, now);
                live.message = some(clip(&p.message, 300));
            }
            _ => {}
        },
        "PreCompact" => enter(live, Activity::Compacting, now),
        "Stop" => {
            let background = background_tasks(payload);
            if background.is_empty() {
                wait(live, false, now);
                live.message = some(clip(&p.last_assistant_message, 300));
            } else {
                // Not a finished turn: what it waits for is what the user sees.
                enter(live, Activity::Background, now);
                live.message = some(clip(&format!("Waiting for: {}", background.join(", ")), 300));
            }
        }
        _ => {}
    }
}

/// Moves to a state, dropping what belonged to the previous one.
fn enter(live: &mut Live, state: Activity, now: Millis) {
    if live.state != state {
        live.state = state;
        live.since = now;
        live.asks = false;
        live.seen = false;
    }
    live.tool = None;
    live.permission = None;
}

/// Waits for the user, who has to do something if it `asks`.
fn wait(live: &mut Live, asks: bool, now: Millis) {
    if live.seen {
        // Another turn right after the one that they saw: a new wait.
        live.since = now.max(live.since + 1);
        live.seen = false;
    }
    enter(live, Activity::Waiting, now);
    live.asks = asks;
}

/// Shows the permission dialog on the screen.
pub fn ask(live: &mut Live, permission: &Permission, now: Millis) {
    if live.permission.as_ref() != Some(permission) {
        let before = live.since;
        enter(live, Activity::Permission, now);
        // Also when it comes right after another one: it is a new wait, and
        // clients tell waits apart by when they began.
        live.since = now.max(before + 1);
        live.permission = Some(permission.clone());
    }
}

/// The permission dialog was answered: Claude goes on, or stops if denied.
pub fn answered(live: &mut Live, denied: bool, now: Millis) {
    enter(live, if denied { Activity::Idle } else { Activity::Working }, now);
}

/// Claude Code reports no hook for an interruption: the turn just stops.
pub fn interrupted(live: &mut Live, now: Millis) {
    enter(live, Activity::Idle, now);
}

/// Claude Code has not said anything since it started, so it is probably asking
/// whether to trust a folder: that comes before any hook.
pub fn silent_start(live: &mut Live, now: Millis) {
    wait(live, true, now);
    live.message = Some("Claude is waiting in its terminal, maybe to trust a folder".into());
}

/// Whether these keys answer a permission dialog, which no hook reports, and
/// if they deny it.
pub fn answers_dialog(keys: &[u8]) -> Option<bool> {
    match keys {
        b"\x1b" | b"\x1b[27u" => Some(true),
        b"\r" | b"\x1b[13u" | [b'1'..=b'9'] => Some(false),
        _ => None,
    }
}

/// Applies the data that Claude Code gives to status lines.
pub fn status_line(live: &mut Live, payload: &Value) {
    let text = |path| payload.pointer(path).and_then(Value::as_str).filter(|s| !s.is_empty());
    let number = |path| payload.pointer(path).and_then(Value::as_f64);
    if let Some(model) = text("/model/display_name").or(text("/model/id")) {
        live.model = Some(model.to_owned());
    }
    let used = number("/context_window/used_percentage").or_else(|| {
        let size = number("/context_window/context_window_size").filter(|&s| s > 0.)?;
        let usage = payload.pointer("/context_window/current_usage")?;
        let parts = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"];
        Some(100. * parts.iter().filter_map(|k| usage.get(k)?.as_f64()).sum::<f64>() / size)
    });
    if let Some(used) = used {
        // Rounded, so that only visible changes reach the clients.
        live.context = Some(used.clamp(0., 100.).round().abs() as f32);
    }
}

/// A tool call in a few words: "Bash: cargo test".
fn tool(name: &str, input: &Value) -> String {
    let summary = summary(input);
    match summary.lines().next().filter(|s| !s.is_empty()) {
        Some(line) => format!("{name}: {}", clip(line, 120)),
        None => name.to_owned(),
    }
}

/// The most telling part of a tool's input, short.
pub fn summary(input: &Value) -> String {
    telling(input, 500)
}

/// The same for a permission: long, because the user decides with it.
pub fn details(input: &Value) -> String {
    telling(input, 3_000)
}

fn telling(input: &Value, max: usize) -> String {
    const KEYS: [&str; 9] =
        ["command", "file_path", "notebook_path", "url", "pattern", "path", "query", "description", "prompt"];
    let Some(map) = input.as_object().filter(|m| !m.is_empty()) else { return String::new() };
    match KEYS.iter().filter_map(|k| map.get(*k)?.as_str()).find(|s| !s.is_empty()) {
        Some(s) => clip(s, max),
        None => clip(&input.to_string(), max),
    }
}

fn some(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// At most `max` characters.
pub fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        None => s.to_owned(),
        Some(_) => {
            let cut = s.char_indices().nth(max - 1).map_or(0, |(i, _)| i);
            format!("{}…", s[..cut].trim_end())
        }
    }
}

/// The title without the spinner that Claude Code animates in it.
pub fn clean_title(title: &str) -> Option<String> {
    let spinner = |c: char| {
        c.is_whitespace()
            || matches!(c, '\u{2800}'..='\u{28ff}' | '◐'..='◓' | '✳' | '✶' | '✻' | '✽' | '✢' | '·')
    };
    some(clip(title.trim_start_matches(spinner), 200))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn after(events: &[(&str, Value)]) -> Live {
        let mut live = Live::default();
        for (i, (event, payload)) in events.iter().enumerate() {
            hook(&mut live, event, payload, i as Millis + 1);
        }
        live
    }

    fn bash(command: &str) -> Value {
        json!({"tool_name": "Bash", "tool_input": {"command": command, "description": "d"}})
    }

    #[test]
    fn a_permission_shows_much_more_of_the_command() {
        let input = serde_json::json!({ "command": "x".repeat(2_000) });
        assert_eq!(details(&input).chars().count(), 2_000);
        assert_eq!(summary(&input).chars().count(), 500);
    }

    #[test]
    fn each_dialog_is_a_wait_of_its_own() {
        let mut live = Live::default();
        let dialog = |id| Permission { id, tool: "Bash".into(), summary: "ls".into(), can_remember: false };
        ask(&mut live, &dialog(1), 10);
        let first = live.since;
        ask(&mut live, &dialog(1), 20);
        assert_eq!(live.since, first, "the same dialog");
        ask(&mut live, &dialog(2), 10);
        assert!(live.since > first, "another one, even at the same moment");
    }

    #[test]
    fn a_turn() {
        let mut events = vec![("SessionStart", json!({"source": "startup"}))];
        assert_eq!(after(&events).state, Activity::Idle);
        events.push(("UserPromptSubmit", json!({"prompt": "hola"})));
        assert_eq!(after(&events).state, Activity::Working);
        events.push(("PreToolUse", bash("cargo test\necho ok")));
        let live = after(&events);
        assert_eq!((live.tool.as_deref(), live.since), (Some("Bash: cargo test"), 2));
        events.push(("PostToolUse", bash("")));
        assert_eq!(after(&events).tool, None);
        events.push(("Stop", json!({"last_assistant_message": " Listo. "})));
        let live = after(&events);
        assert_eq!((live.state, live.message.as_deref(), live.since), (Activity::Waiting, Some("Listo."), 5));
        // The reminder after a while does not hide the answer.
        events.push(("Notification", json!({"notification_type": "idle_prompt", "message": "waiting"})));
        assert_eq!(after(&events).message.as_deref(), Some("Listo."));
        events.push(("UserPromptSubmit", json!({})));
        assert_eq!(after(&events).message, None);
    }

    #[test]
    fn permissions() {
        let permission = Permission { id: 1, tool: "Bash".into(), summary: "ls".into(), can_remember: false };
        let mut live = after(&[("PreToolUse", bash("ls"))]);
        ask(&mut live, &permission, 5);
        ask(&mut live, &permission, 6);
        assert_eq!((live.state, live.since, &live.permission), (Activity::Permission, 5, &Some(permission)));
        let prompt = json!({"notification_type": "permission_prompt", "message": "needs permission"});
        hook(&mut live, "Notification", &prompt, 7);
        assert!(live.permission.is_some() && live.message.is_none());
        for (denied, state) in [(true, Activity::Idle), (false, Activity::Working)] {
            let mut live = live.clone();
            answered(&mut live, denied, 9);
            assert_eq!((live.state, live.permission), (state, None));
        }
        // Without a hook, as for the network of a sandbox.
        let live = after(&[("Notification", prompt)]);
        assert_eq!((live.state, live.message.as_deref()), (Activity::Permission, Some("needs permission")));
    }

    #[test]
    fn keys_that_answer_a_dialog() {
        let cases =
            [("1", Some(false)), ("\r", Some(false)), ("\x1b", Some(true)), ("\x1b[B", None), ("x", None)];
        for (keys, want) in cases {
            assert_eq!(answers_dialog(keys.as_bytes()), want, "{keys:?}");
        }
    }

    #[test]
    fn questions_wait_for_the_user() {
        let input = json!({"questions": [{"question": "¿Cuál?"}]});
        let live = after(&[("PreToolUse", json!({"tool_name": "AskUserQuestion", "tool_input": input}))]);
        assert_eq!((live.state, live.message.as_deref()), (Activity::Waiting, Some("¿Cuál?")));
    }

    #[test]
    fn only_a_turn_that_ended_is_over_once_it_is_seen() {
        let reminder = json!({"notification_type": "idle_prompt", "message": "waiting"});
        let mut live = after(&[("UserPromptSubmit", json!({})), ("Stop", json!({}))]);
        assert!(!live.asks && !live.seen);
        let first = live.since;
        live.seen = true;
        hook(&mut live, "Notification", &reminder, 60);
        assert!(live.seen, "it reminds of the turn that they saw");
        assert_eq!(live.since, first);

        // Another one ends without anything in between.
        hook(&mut live, "Stop", &json!({}), first);
        assert!(!live.seen && live.since > first, "a new wait, even at the same moment");
        live.seen = true;
        hook(&mut live, "UserPromptSubmit", &json!({}), 70);
        hook(&mut live, "Stop", &json!({}), 80);
        assert_eq!((live.seen, live.since), (false, 80));

        let mut live = Live::default();
        silent_start(&mut live, 1);
        assert!(live.asks, "Claude Code shows a dialog");
        hook(&mut live, "SessionStart", &json!({}), 2);
        assert!(!live.asks);
        let live = after(&[("PermissionRequest", json!({"tool_name": "AskUserQuestion"}))]);
        assert!(live.asks);
    }

    #[test]
    fn a_turn_that_ends_with_background_work_is_not_waiting_for_the_user() {
        let shell = json!({"background_tasks": [{"id": "t1", "type": "shell", "status": "running", "description": "integration run"}]});
        let mut events = vec![("UserPromptSubmit", json!({})), ("Stop", shell.clone())];
        let live = after(&events);
        assert_eq!(
            (live.state, live.message.as_deref()),
            (Activity::Background, Some("Waiting for: integration run"))
        );
        assert!(!live.asks && !live.seen, "nothing is asked of the user");
        // The work ends and Claude Code starts a new turn, which ends normally.
        events.push(("UserPromptSubmit", json!({})));
        assert_eq!(after(&events).state, Activity::Working);
        events.push(("Stop", json!({"background_tasks": []})));
        assert_eq!(after(&events).state, Activity::Waiting);
    }

    #[test]
    fn background_tasks_are_read_from_the_stop_input() {
        let tasks = |list: Value| background_tasks(&json!({"background_tasks": list}));
        assert_eq!(tasks(json!([])), Vec::<String>::new());
        assert_eq!(background_tasks(&json!({})), Vec::<String>::new(), "older versions say nothing");
        assert_eq!(background_tasks(&json!({"background_tasks": "x"})), Vec::<String>::new());
        let mixed = json!([
            {"id": "a", "status": "completed", "description": "done"},
            {"id": "b", "status": "running", "description": "  "},
            {"id": "c", "status": "running"},
            {"id": "d", "status": "running", "description": "server"},
        ]);
        assert_eq!(tasks(mixed), ["c", "server"]);
        let long = "x".repeat(500);
        assert!(tasks(json!([{"id": "e", "description": long}]))[0].chars().count() <= 121);
    }

    #[test]
    fn unexpected_payloads_are_harmless() {
        for payload in [Value::Null, json!([1]), json!({"tool_name": 5}), json!({"tool_input": "x"})] {
            for event in ["PreToolUse", "PermissionRequest", "Notification", "Stop", "Nuevo"] {
                hook(&mut Live::default(), event, &payload, 1);
            }
            status_line(&mut Live::default(), &payload);
        }
    }

    #[test]
    fn status_line_data() {
        let mut live = Live::default();
        let usage =
            json!({"input_tokens": 10, "cache_creation_input_tokens": 20, "cache_read_input_tokens": 30});
        status_line(
            &mut live,
            &json!({"model": {"display_name": "Opus"}, 
                "context_window": {"context_window_size": 200, "current_usage": usage}}),
        );
        assert_eq!((live.model.as_deref(), live.context), (Some("Opus"), Some(30.)));
        status_line(&mut live, &json!({"context_window": {"used_percentage": 41.6}}));
        assert_eq!((live.model.as_deref(), live.context), (Some("Opus"), Some(42.)));
    }

    #[test]
    fn clips_by_characters() {
        assert_eq!(clip("ñandú", 5), "ñandú");
        assert_eq!(clip("ñandúes", 5), "ñand…");
    }

    #[test]
    fn titles() {
        assert_eq!(clean_title("✳ Arreglar tests").as_deref(), Some("Arreglar tests"));
        assert_eq!(clean_title("⠂ Arreglar tests").as_deref(), Some("Arreglar tests"));
        assert_eq!(clean_title("◐ Arreglar tests").as_deref(), Some("Arreglar tests"));
        assert_eq!(clean_title("~/dev").as_deref(), Some("~/dev"));
        assert_eq!(clean_title("⠂ "), None);
    }
}
