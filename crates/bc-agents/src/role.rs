/// A job that an agent can do. Its system prompt is `role.<name>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Role {
    pub name: String,
    /// Defaults of Claude Code. Other backends have their own models.
    pub model: String,
    pub effort: String,
    /// Tools it may use without asking, as in `claude --allowedTools`.
    pub allowed: Vec<String>,
    /// May change files.
    pub edits: bool,
    /// Used by better-code itself, not offered to delegate.
    pub internal: bool,
}

const READ: &[&str] = &[
    "Read",
    "Grep",
    "Glob",
    "Bash(git diff:*)",
    "Bash(git status:*)",
    "Bash(git log:*)",
    "Bash(git show:*)",
    "Bash(git ls-files:*)",
    "Bash(ls:*)",
    "Bash(bcode diff:*)",
    "Bash(bcode note:*)",
    "Bash(bcode message:*)",
    "Bash(bcode result:*)",
    "Bash(bcode memory search:*)",
    "Bash(bcode memory get:*)",
    "Bash(bcode memory propose:*)",
];

impl Role {
    pub fn all() -> Vec<Self> {
        let role = |name: &str, effort: &str, allowed: &[&[&str]]| Self {
            name: name.into(),
            model: "sonnet".into(),
            effort: effort.into(),
            allowed: allowed.concat().into_iter().map(str::to_owned).collect(),
            edits: false,
            internal: false,
        };
        let edits = |role| Self { edits: true, ..role };
        let internal = |role| Self { internal: true, ..role };
        let haiku = |role| Self { model: "haiku".into(), ..role };
        vec![
            // The only one that says whether the criteria of a stage are met.
            role("review", "high", &[&["Bash(bcode criterion:*)"], READ]),
            edits(role("tests", "medium", &[&["Edit", "Write", "Bash"], READ])),
            role("read", "low", &[READ]),
            role("analyze", "medium", &[READ]),
            edits(role(
                "implement",
                "medium",
                &[&["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash", "WebFetch"], READ],
            )),
            role("explore", "low", &[READ]),
            // Steps of a workflow that the user defines. What to do comes in the brief.
            internal(role("step", "medium", &[&["Bash"], READ])),
            internal(edits(role("step-edit", "medium", &[&["Edit", "Write", "MultiEdit", "Bash"], READ]))),
            internal(edits(role(
                "merge",
                "medium",
                &[
                    &[
                        "Edit",
                        "Write",
                        "MultiEdit",
                        "Bash(git add:*)",
                        "Bash(git checkout --ours:*)",
                        "Bash(git checkout --theirs:*)",
                        "Bash(git rm:*)",
                        "Bash(bcode ask:*)",
                    ],
                    READ,
                ],
            ))),
            internal(haiku(role("commit", "low", &[&["Bash(bcode propose:*)"], READ]))),
            internal(haiku(role("memory", "low", &[&["Bash(bcode memory propose:*)"]]))),
            internal(role(
                "memory-scan",
                "medium",
                &[&[
                    "Read",
                    "Grep",
                    "Glob",
                    "Bash(git log:*)",
                    "Bash(git show:*)",
                    "Bash(git blame:*)",
                    "Bash(git ls-files:*)",
                    "Bash(ls:*)",
                    "Bash(bcode memory propose:*)",
                ]],
            )),
        ]
    }

    pub fn find(name: &str) -> Option<Self> {
        Self::all().into_iter().find(|role| role.name == name)
    }

    /// Whether it may run any command.
    pub fn runs_commands(&self) -> bool {
        self.allowed.iter().any(|tool| tool == "Bash")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Prompts;

    #[test]
    fn every_role_has_a_prompt() {
        for role in Role::all() {
            assert!(Prompts::get(&format!("role.{}", role.name)).is_some(), "{}", role.name);
        }
    }

    #[test]
    fn only_roles_that_edit_can_use_the_editing_tools() {
        for role in Role::all() {
            let tools = role.allowed.iter().any(|tool| tool == "Edit" || tool == "Write");
            assert_eq!(tools, role.edits, "{}", role.name);
        }
        assert!(Role::find("tests").unwrap().runs_commands());
        assert!(!Role::find("review").unwrap().runs_commands());
        let commit = Role::find("commit").unwrap();
        assert!(!commit.allowed.iter().any(|tool| tool.contains("git add") || tool.contains("git commit")));
        assert_eq!(Role::find("nope"), None);
    }
}
