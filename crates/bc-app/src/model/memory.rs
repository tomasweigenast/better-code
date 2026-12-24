//! What the memory of a project says to the user, as plain functions.

use bc_proto::{
    Memory, MemoryDraft, MemoryKind, MemorySource, Millis, Origin, Project, ProjectMemory, Proposal,
    Provenance,
};

/// Every kind, in the order of the filter.
pub const KINDS: [MemoryKind; 4] =
    [MemoryKind::Decision, MemoryKind::Convention, MemoryKind::Gotcha, MemoryKind::Fact];

/// Who a request is about: the primary folder of the project, and the
/// project itself by its id.
pub fn origin(project: &Project) -> Origin {
    let directory = project.primary().map(|folder| folder.path.clone()).unwrap_or_default();
    Origin { session: None, agent: None, directory, project: Some(project.id.to_string()) }
}

pub fn kind_name(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::Decision => "Decision",
        MemoryKind::Convention => "Convention",
        MemoryKind::Gotcha => "Gotcha",
        MemoryKind::Fact => "Fact",
    }
}

pub fn source_name(source: MemorySource) -> &'static str {
    match source {
        MemorySource::User => "Written by you",
        MemorySource::Proposal => "Proposed by an agent",
        MemorySource::Extraction => "Found in finished work",
        MemorySource::Scan => "Found in the files",
    }
}

/// Who wrote it and from where, in a line: `you`, `review (codex) · plan
/// shop-redesign`.
pub fn who(by: &Provenance) -> String {
    let author = if by.author.trim().is_empty() { "you" } else { by.author.trim() };
    match &by.plan {
        Some(plan) => format!("{author} · plan {}", plan.plan),
        None => author.to_owned(),
    }
}

/// Pinned first, then the ones changed last.
pub fn sort(memories: &mut [Memory]) {
    memories
        .sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated_at.cmp(&a.updated_at)).then(a.id.cmp(&b.id)));
}

/// The fields that differ between two versions of a memory, by their names.
pub fn changed_fields(before: &MemoryDraft, after: &MemoryDraft) -> Vec<&'static str> {
    let mut changed = vec![];
    if before.kind != after.kind {
        changed.push("kind");
    }
    if before.title != after.title {
        changed.push("title");
    }
    if before.content != after.content {
        changed.push("content");
    }
    if before.topic != after.topic {
        changed.push("topic");
    }
    if before.folder != after.folder {
        changed.push("folder");
    }
    if before.keywords != after.keywords {
        changed.push("keywords");
    }
    changed
}

/// Which memories are shown, by why somebody should look at them again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    FilesChanged,
    NeverUsed,
}

impl Doubt {
    pub const ALL: [Self; 2] = [Self::FilesChanged, Self::NeverUsed];

    pub fn name(self) -> &'static str {
        match self {
            Self::FilesChanged => "Files changed",
            Self::NeverUsed => "Never used",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::FilesChanged => "A file that they name is not as it was when they were saved",
            Self::NeverUsed => "In 30 days or more, no session or agent was given them",
        }
    }

    pub fn is_of(self, memory: &Memory) -> bool {
        match self {
            Self::FilesChanged => !memory.trust.changed_files.is_empty(),
            Self::NeverUsed => memory.trust.unused,
        }
    }
}

/// How much sessions and agents were given a memory.
pub fn uses(memory: &Memory, now: Millis) -> String {
    let last = memory.trust.last_shown.map(|at| crate::model::when(now, at));
    match (memory.trust.shown, last) {
        (1, Some(last)) => format!("Once, {last}"),
        (n, Some(last)) => format!("{n} times, the last one {last}"),
        (_, None) => "Never".to_owned(),
    }
}

/// The saved memory about the same that is the closest to a proposal, and
/// whether it is the one with its topic, that saving the proposal changes.
pub fn closest(proposal: &Proposal) -> Option<(&Memory, bool)> {
    let memory = proposal.similar.first()?;
    Some((memory, proposal.draft.topic.is_some() && proposal.draft.topic == memory.draft.topic))
}

/// Whether a draft can be sent at all. The core says the rest.
pub fn is_complete(draft: &MemoryDraft) -> bool {
    !draft.title.trim().is_empty() && !draft.content.trim().is_empty()
}

/// What the memory of a project is, in a line for the sidebar and the
/// palette.
pub fn summary(memory: &ProjectMemory) -> String {
    let saved = match memory.memories {
        0 => "Nothing saved".to_owned(),
        1 => "1 memory".to_owned(),
        n => format!("{n} memories"),
    };
    match memory.pending {
        0 => saved,
        n => format!("{saved} · {n} to review"),
    }
}

/// The time of a memory for a list, as the day it was last changed.
pub fn changed_at(memory: &Memory) -> Millis {
    memory.updated_at
}

#[cfg(test)]
mod tests {
    use bc_proto::PlanRef;

    use super::*;

    fn memory(id: i64, pinned: bool, updated_at: Millis) -> Memory {
        Memory {
            id,
            project: 1,
            draft: MemoryDraft { title: format!("m{id}"), ..MemoryDraft::default() },
            pinned,
            by: Provenance::default(),
            created_at: 0,
            updated_at,
            revision: 1,
            trust: Default::default(),
        }
    }

    #[test]
    fn pinned_come_first_then_the_last_changed() {
        let mut list =
            vec![memory(1, false, 30), memory(2, true, 10), memory(3, false, 50), memory(4, true, 20)];
        sort(&mut list);
        assert_eq!(list.iter().map(|m| m.id).collect::<Vec<_>>(), [4, 2, 3, 1]);
    }

    #[test]
    fn origin_points_at_the_primary_folder_and_the_project_id() {
        let project = crate::model::tests::project(7, "shop", &["api", "web"]);
        let origin = origin(&project);
        assert_eq!(origin.project.as_deref(), Some("7"));
        assert_eq!(origin.directory, project.primary().unwrap().path);
        assert!(origin.session.is_none() && origin.agent.is_none());
    }

    #[test]
    fn who_names_the_plan_of_a_memory_and_says_you_by_default() {
        assert_eq!(who(&Provenance::default()), "you");
        let by = Provenance {
            author: "review (codex)".into(),
            plan: Some(PlanRef { plan: "shop-redesign".into(), stage: None }),
            ..Provenance::default()
        };
        assert_eq!(who(&by), "review (codex) · plan shop-redesign");
    }

    #[test]
    fn changed_fields_names_only_what_differs() {
        let before =
            MemoryDraft { title: "Use Postgres".into(), content: "Since 2024".into(), ..Default::default() };
        let after = MemoryDraft { content: "Since 2025".into(), ..before.clone() };
        assert_eq!(changed_fields(&before, &after), ["content"]);
        let after = MemoryDraft { keywords: "database".into(), ..before.clone() };
        assert_eq!(changed_fields(&before, &after), ["keywords"]);
        assert!(changed_fields(&before, &before).is_empty());
    }

    #[test]
    fn uses_say_how_many_and_when() {
        let mut memory = memory(1, false, 0);
        assert_eq!(uses(&memory, 0), "Never");
        let now = 10 * 3_600_000;
        memory.trust.last_shown = Some(now - 2 * 3_600_000);
        memory.trust.shown = 1;
        assert!(uses(&memory, now).starts_with("Once, 2"), "{}", uses(&memory, now));
        memory.trust.shown = 4;
        assert!(uses(&memory, now).starts_with("4 times, the last one 2"));
    }

    #[test]
    fn the_doubts_are_about_the_files_and_the_uses() {
        let mut memory = memory(1, false, 0);
        assert!(!Doubt::ALL.iter().any(|doubt| doubt.is_of(&memory)));
        memory.trust.unused = true;
        assert_eq!(Doubt::ALL.map(|doubt| doubt.is_of(&memory)), [false, true]);
    }

    #[test]
    fn a_draft_needs_a_title_and_content() {
        let mut draft = MemoryDraft { title: " ".into(), content: "x".into(), ..Default::default() };
        assert!(!is_complete(&draft));
        draft.title = "Title".into();
        assert!(is_complete(&draft));
        draft.content = "\n ".into();
        assert!(!is_complete(&draft));
    }

    #[test]
    fn summary_counts_what_waits_for_review() {
        let none = ProjectMemory { project: 1, memories: 0, pending: 0, revision: 1 };
        assert_eq!(summary(&none), "Nothing saved");
        let some = ProjectMemory { memories: 12, pending: 4, ..none };
        assert_eq!(summary(&some), "12 memories · 4 to review");
        assert_eq!(summary(&ProjectMemory { memories: 1, ..some }), "1 memory · 4 to review");
    }
}
