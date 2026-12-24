//! Permission dialogs. Claude Code shows the dialog and runs our hook at the
//! same time, and takes whichever answers first: so the hook waits here for an
//! answer given outside of the terminal.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};

use bc_proto::{HookOutput, Permission, PermissionAnswer};
use serde_json::{Value, json};

/// The dialogs of a session, in the order that Claude Code shows them.
#[derive(Default)]
pub struct Queue(VecDeque<Request>);

struct Request {
    permission: Permission,
    tool: Value,
    input: Value,
    /// Updates that make the answer permanent.
    remember: Vec<Value>,
    answer: Sender<HookOutput>,
}

impl Queue {
    /// Adds a dialog with the id that no other dialog has. The hook gets its
    /// output from what this returns, or an error if it was answered in the
    /// terminal.
    pub fn push(&mut self, id: u64, payload: &Value, summary: String) -> Receiver<HookOutput> {
        let (answer, output) = channel();
        // Not the ones that change the permission mode, which is much more
        // than what "always allow" says.
        let remember: Vec<Value> = payload["permission_suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| matches!(s["type"].as_str(), Some("addRules" | "addDirectories")))
            .cloned()
            .collect();
        self.0.push_back(Request {
            permission: Permission {
                id,
                tool: payload["tool_name"].as_str().unwrap_or("a tool").to_owned(),
                summary,
                can_remember: !remember.is_empty(),
            },
            tool: payload["tool_name"].clone(),
            input: payload["tool_input"].clone(),
            remember,
            answer,
        });
        output
    }

    /// The dialog on the screen.
    pub fn current(&self) -> Option<&Permission> {
        self.0.front().map(|r| &r.permission)
    }

    /// Answers the dialog on the screen. False if there is none.
    pub fn answer(&mut self, answer: PermissionAnswer) -> bool {
        let Some(request) = self.0.pop_front() else { return false };
        let mut decision = match answer {
            // As "No" in the dialog: Claude stops and waits for the user.
            PermissionAnswer::Deny => {
                json!({"behavior": "deny", "message": "The user denied this.", "interrupt": true})
            }
            PermissionAnswer::Allow | PermissionAnswer::AllowAlways => json!({"behavior": "allow"}),
        };
        if answer == PermissionAnswer::AllowAlways {
            decision["updatedPermissions"] = request.remember.into();
        }
        // This tool requires it.
        if answer != PermissionAnswer::Deny && request.tool == "ExitPlanMode" {
            decision["updatedInput"] = request.input;
        }
        let output =
            json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}});
        // If the hook is gone, so is the dialog.
        request.answer.send(HookOutput { stdout: Some(output) }).is_ok()
    }

    /// The dialog on the screen was answered in the terminal.
    pub fn answered_in_terminal(&mut self) {
        self.0.pop_front();
    }

    /// A tool ran, so its dialog, if it had one, was answered.
    pub fn tool_ran(&mut self, payload: &Value) {
        let same = |r: &Request| r.tool == payload["tool_name"] && r.input == payload["tool_input"];
        if let Some(i) = self.0.iter().position(same) {
            self.0.remove(i);
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(tool: &str, command: &str) -> Value {
        json!({"tool_name": tool, "tool_input": {"command": command}, "permission_suggestions": [
            {"type": "setMode", "mode": "acceptEdits", "destination": "session"},
            {"type": "addRules", "rules": [{"toolName": tool}], "behavior": "allow", "destination": "localSettings"},
        ]})
    }

    fn decision(output: &Receiver<HookOutput>) -> Value {
        output.try_recv().unwrap().stdout.unwrap()["hookSpecificOutput"]["decision"].clone()
    }

    #[test]
    fn answers_go_to_the_dialog_on_the_screen() {
        let mut queue = Queue::default();
        let first = queue.push(1, &request("Bash", "a"), "a".into());
        let second = queue.push(2, &request("Bash", "b"), "b".into());
        assert_eq!(queue.current().unwrap().summary, "a");
        assert!(queue.answer(PermissionAnswer::Allow));
        assert_eq!(decision(&first), json!({"behavior": "allow"}));
        assert!(second.try_recv().is_err());
        assert!(queue.answer(PermissionAnswer::Deny));
        assert_eq!(decision(&second)["interrupt"], true);
        assert!(!queue.answer(PermissionAnswer::Allow));
    }

    #[test]
    fn always_does_not_change_the_permission_mode() {
        let mut queue = Queue::default();
        let output = queue.push(1, &request("Bash", "a"), String::new());
        assert!(queue.current().unwrap().can_remember);
        queue.answer(PermissionAnswer::AllowAlways);
        let updates = decision(&output)["updatedPermissions"].clone();
        assert_eq!((updates.as_array().unwrap().len(), &updates[0]["type"]), (1, &json!("addRules")));

        let mode = json!({"tool_name": "Edit", "permission_suggestions": [{"type": "setMode"}]});
        let _output = queue.push(2, &mode, String::new());
        assert!(!queue.current().unwrap().can_remember);
    }

    #[test]
    fn a_plan_is_approved_with_its_input() {
        let mut queue = Queue::default();
        let output = queue.push(1, &request("ExitPlanMode", "plan"), String::new());
        queue.answer(PermissionAnswer::Allow);
        assert_eq!(decision(&output)["updatedInput"], json!({"command": "plan"}));
    }

    #[test]
    fn dialogs_answered_in_the_terminal_release_their_hooks() {
        let mut queue = Queue::default();
        let first = queue.push(1, &request("Bash", "a"), "a".into());
        let second = queue.push(2, &request("Bash", "b"), "b".into());
        queue.tool_ran(&request("Bash", "otro"));
        assert_eq!(queue.current().unwrap().summary, "a");
        queue.tool_ran(&request("Bash", "b"));
        assert!(second.recv().is_err());
        queue.answered_in_terminal();
        assert!(first.recv().is_err());
        assert_eq!(queue.current(), None);
    }
}
