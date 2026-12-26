//! What an agent did, in the pieces that are shown.

use std::collections::HashMap;

use bc_proto::{Entry, Origin, Request, What};

/// How much of an output is shown: a build log would stop the window.
const MAX_LINES: usize = 400;
const MAX_BYTES: usize = 40_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Note(String),
    Phase(String),
    Brief {
        role: String,
        text: String,
    },
    /// Markdown.
    Text(String),
    Tool(Tool),
    Output(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    /// The id of the call: what the core needs to stop its command.
    pub id: String,
    pub name: String,
    pub summary: String,
    pub input: String,
    /// None while it runs.
    pub output: Option<String>,
    pub failed: bool,
}

impl Tool {
    /// Whether the button that stops its command is shown: only for the Bash
    /// call of a Claude Code agent, while the call runs and the agent is not over.
    pub fn stoppable(&self, backend: &str, agent_running: bool) -> bool {
        self.output.is_none() && agent_running && self.name == "Bash" && backend == "claude"
    }
}

/// What the button asks the core to do: stop the command of this call.
pub fn stop_request(agent: &str, tool: &Tool) -> Request {
    Request::StopCommand { origin: Origin::default(), agent: agent.into(), tool: Some(tool.id.clone()) }
}

#[derive(Default)]
pub struct Transcript {
    items: Vec<Item>,
    /// The calls without a result, by their id.
    open: HashMap<String, usize>,
}

/// What an entry did to the list.
#[derive(Debug, PartialEq)]
pub enum Effect {
    Added,
    Changed(usize),
}

impl Transcript {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn add(&mut self, entry: Entry) -> Effect {
        let item = match entry.what {
            What::Note { text } => Item::Note(text),
            What::Phase { text } => Item::Phase(text),
            What::Brief { role, text } => Item::Brief { role, text },
            What::Text { text } => Item::Text(text),
            What::Tool { id, name, summary, input } => {
                self.open.insert(id.clone(), self.items.len());
                Item::Tool(Tool { id, name, summary, input, output: None, failed: false })
            }
            What::ToolResult { id, output, error } => {
                let call = self.open.remove(&id);
                if let Some(ix) = call
                    && let Item::Tool(tool) = &mut self.items[ix]
                {
                    (tool.output, tool.failed) = (Some(cut(&output)), error);
                    return Effect::Changed(ix);
                }
                Item::Output(cut(&output))
            }
            What::Output { text } => {
                if let Some(Item::Output(last)) = self.items.last_mut() {
                    *last = cut(&format!("{}\n{}", last.trim_end_matches('\n'), text));
                    return Effect::Changed(self.items.len() - 1);
                }
                Item::Output(cut(&text))
            }
        };
        self.items.push(item);
        Effect::Added
    }

    /// Whether the last thing it wrote is this.
    pub fn ends_with(&self, text: &str) -> bool {
        let last = self.items.iter().rev().find_map(|item| match item {
            Item::Text(text) => Some(text),
            _ => None,
        });
        last.is_some_and(|last| last.trim() == text.trim())
    }
}

/// The end of a long text, which is where commands say how it went.
fn cut(text: &str) -> String {
    let text = text.trim_end();
    let mut start = text.len().saturating_sub(MAX_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let lines = text[start..].rmatch_indices('\n').nth(MAX_LINES - 1);
    start += lines.map_or(0, |(ix, _)| ix + 1);
    if start == 0 { text.to_owned() } else { format!("…\n{}", &text[start..]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(what: What) -> Entry {
        Entry { at: 0, what }
    }

    fn call(id: &str) -> Entry {
        let (name, summary) = ("Bash".into(), format!("run {id}"));
        entry(What::Tool { id: id.into(), name, summary, input: String::new() })
    }

    fn result(id: &str, output: &str, error: bool) -> Entry {
        entry(What::ToolResult { id: id.into(), output: output.into(), error })
    }

    fn outputs(transcript: &Transcript) -> Vec<Option<&str>> {
        let tools = transcript.items().iter().filter_map(|item| match item {
            Item::Tool(tool) => Some(tool.output.as_deref()),
            _ => None,
        });
        tools.collect()
    }

    #[test]
    fn results_go_to_their_calls() {
        let mut t = Transcript::default();
        assert_eq!(t.add(call("1")), Effect::Added);
        assert_eq!(t.add(call("2")), Effect::Added);
        assert_eq!(t.add(result("1", "one\n", false)), Effect::Changed(0));
        assert_eq!(outputs(&t), [Some("one"), None]);
        assert_eq!(t.add(result("2", "two", true)), Effect::Changed(1));
        assert!(matches!(&t.items()[1], Item::Tool(tool) if tool.failed));
    }

    #[test]
    fn a_result_without_its_call_is_not_lost() {
        let mut t = Transcript::default();
        assert_eq!(t.add(result("9", "lost", false)), Effect::Added);
        assert_eq!(t.items(), [Item::Output("lost".into())]);
    }

    #[test]
    fn calls_without_an_id_get_the_result_that_follows() {
        let mut t = Transcript::default();
        for output in ["one", "two"] {
            t.add(call(""));
            t.add(result("", output, false));
        }
        assert_eq!(outputs(&t), [Some("one"), Some("two")]);
    }

    #[test]
    fn raw_output_is_one_piece() {
        let mut t = Transcript::default();
        for text in ["a\n", "b"] {
            t.add(entry(What::Output { text: text.into() }));
        }
        assert_eq!(t.items(), [Item::Output("a\nb".into())]);
        t.add(entry(What::Text { text: "done".into() }));
        assert_eq!(t.add(entry(What::Output { text: "c".into() })), Effect::Added);
    }

    #[test]
    fn the_answer_is_recognized() {
        let mut t = Transcript::default();
        assert!(!t.ends_with(""));
        t.add(entry(What::Text { text: "All good\n".into() }));
        t.add(call("1"));
        assert!(t.ends_with("All good"));
        assert!(!t.ends_with("good"));
    }

    #[test]
    fn only_a_running_bash_call_of_claude_can_be_stopped() {
        let mut t = Transcript::default();
        t.add(call("1"));
        let Item::Tool(tool) = &t.items()[0] else { panic!("a tool") };
        assert!(tool.stoppable("claude", true));
        assert!(!tool.stoppable("claude", false), "not once the agent is over");
        assert!(!tool.stoppable("codex", true), "other backends can't be found the same way");
        let mut done = tool.clone();
        done.output = Some("ok".into());
        assert!(!done.stoppable("claude", true), "not once the command ended");
        let read = Tool { name: "Read".into(), ..tool.clone() };
        assert!(!read.stoppable("claude", true));
    }

    #[test]
    fn the_button_asks_for_the_command_of_its_call() {
        let mut t = Transcript::default();
        t.add(call("tool-7"));
        let Item::Tool(tool) = &t.items()[0] else { panic!("a tool") };
        match stop_request("k3f9", tool) {
            Request::StopCommand { origin, agent, tool } => {
                assert!(origin.agent.is_none());
                assert_eq!((agent.as_str(), tool.as_deref()), ("k3f9", Some("tool-7")));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn long_outputs_keep_their_end() {
        assert_eq!(cut("a\nb\n"), "a\nb");
        let lines: Vec<_> = (0..1000).map(|n| n.to_string()).collect();
        let short = cut(&lines.join("\n"));
        assert_eq!(short.lines().count(), MAX_LINES + 1);
        assert!(short.starts_with("…\n600\n") && short.ends_with("\n999"));
        // In the middle of a letter.
        let wide = cut(&"ñ".repeat(MAX_BYTES + 1));
        assert!(wide.starts_with("…\nñ") && wide.len() <= MAX_BYTES + 4);
    }
}
