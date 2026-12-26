//! What a Claude Code agent left running in the background, from the events of
//! `stream-json`. It ends its turn meanwhile, and gets a new one when that ends.

use std::collections::HashMap;

use bc_proto::What;
use serde_json::Value;

use crate::transcript::text;

/// Something that runs in the background: nearly always a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    /// The tool call that started it, if it is known.
    pub tool: Option<String>,
    /// What Claude Code says that it is.
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Background {
    pub tasks: Vec<Task>,
    /// Whether the agent ended its turn, and only waits for them.
    pub waiting: bool,
}

/// Follows the events, which come one by one.
#[derive(Default)]
pub(crate) struct Tracker {
    /// The tool call that started each task.
    tools: HashMap<String, String>,
    /// The tasks that run, with what they are.
    running: Vec<(String, String)>,
    turn_over: bool,
    told: Background,
}

impl Tracker {
    /// How it is now, if this event changed it.
    pub fn saw(&mut self, event: &Value) -> Option<Background> {
        match (text(event, "/type"), text(event, "/subtype")) {
            ("system", "task_started") => {
                let (task, tool) = (text(event, "/task_id"), text(event, "/tool_use_id"));
                if !tool.is_empty() {
                    self.tools.insert(task.into(), tool.into());
                }
            }
            // All of them, each time. The ambient ones are of Claude Code itself.
            ("system", "background_tasks_changed") => {
                let tasks = event["tasks"].as_array().into_iter().flatten();
                self.running = tasks
                    .filter(|task| task["ambient"] != true)
                    .map(|task| (text(task, "/task_id").to_owned(), text(task, "/description").to_owned()))
                    .collect();
            }
            ("assistant", _) => self.turn_over = false,
            ("result", _) => self.turn_over = true,
            _ => return None,
        }
        self.change()
    }

    /// The answer of a tool says which task its command became, also when the
    /// start of the task did not say it.
    pub fn result(&mut self, what: &What) -> Option<Background> {
        let What::ToolResult { id: tool, output, .. } = what else { return None };
        let task = self.running.iter().map(|(id, _)| id).find(|id| {
            !self.tools.contains_key(*id) && !id.is_empty() && output.contains(&format!("ID: {id}"))
        })?;
        self.tools.insert(task.clone(), tool.clone());
        self.change()
    }

    fn change(&mut self) -> Option<Background> {
        let task = |(id, description): &(String, String)| Task {
            id: id.clone(),
            tool: self.tools.get(id).cloned(),
            description: description.clone(),
        };
        let tasks: Vec<_> = self.running.iter().map(task).collect();
        let now = Background { waiting: self.turn_over && !tasks.is_empty(), tasks };
        (now != self.told).then(|| {
            self.told = now.clone();
            now
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn changed(tasks: Value) -> Value {
        json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks})
    }

    #[test]
    fn a_command_in_the_background_is_followed_until_it_ends() {
        let mut tracker = Tracker::default();
        let started =
            json!({"type": "system", "subtype": "task_started", "task_id": "b1", "tool_use_id": "t1"});
        assert_eq!(tracker.saw(&started), None, "it may be in the foreground");
        let one = changed(json!([{"task_id": "b1", "task_type": "local_bash", "description": "grep all"}]));
        let now = tracker.saw(&one).unwrap();
        let task = Task { id: "b1".into(), tool: Some("t1".into()), description: "grep all".into() };
        assert_eq!(now, Background { tasks: vec![task], waiting: false });
        assert_eq!(tracker.saw(&one), None, "nothing changed");
        assert_eq!(tracker.saw(&json!({"type": "assistant"})), None);
        assert!(tracker.saw(&json!({"type": "result"})).unwrap().waiting, "its turn is over");
        assert_eq!(tracker.saw(&changed(json!([]))), Some(Background::default()));
        // The turn that follows, and its end, have nothing to wait for.
        assert_eq!(tracker.saw(&json!({"type": "assistant"})), None);
        assert_eq!(tracker.saw(&json!({"type": "result"})), None);
    }

    #[test]
    fn the_answer_of_the_tool_also_tells_which_call_it_is() {
        let mut tracker = Tracker::default();
        let mine = json!({"task_id": "b1", "description": "x"});
        let theirs = json!({"task_id": "b2", "description": "y", "ambient": true});
        let now = tracker.saw(&changed(json!([mine, theirs]))).unwrap();
        assert_eq!((now.tasks.len(), &now.tasks[0].tool), (1, &None));
        let answer = |output: &str| What::ToolResult { id: "t1".into(), output: output.into(), error: false };
        assert_eq!(tracker.result(&answer("nothing")), None);
        let now = tracker.result(&answer("moved to the background (ID: b1). Output…")).unwrap();
        assert_eq!(now.tasks[0].tool.as_deref(), Some("t1"));
    }
}
