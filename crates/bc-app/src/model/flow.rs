//! What the UI shows about the work on a task, and who can do it.

use bc_proto::{
    Activity, Before, ChangedFile, Check, CheckState, Flow, LineCount, Note, NoteKind, ProjectId,
    RepoChanges, Session, SessionKind, Snapshot, Stage, Task,
};

use super::{State, first_line, label, plain, state};

/// What a stage is called where there is room for a word or two.
pub fn stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Working => "On its task",
        Stage::Fixing => "Fixing",
        Stage::Continuing => "Continuing",
        Stage::Stopped => "Not finished?",
        Stage::Checking => "Checking",
        Stage::Drafting => "Writing the message",
        Stage::Approval => "To approve",
        Stage::Committing => "Committing",
        Stage::Clearing => "Clearing",
    }
}

/// The same in a sentence.
pub fn stage_sentence(flow: &Flow) -> String {
    match flow.stage {
        Stage::Working => "Works on the task".into(),
        Stage::Fixing if flow.round > 0 => "Fixes what the checks found".into(),
        Stage::Fixing => "Fixes what you asked for".into(),
        Stage::Continuing => "Goes on after it had finished, because you wrote to it".into(),
        Stage::Stopped => "Ended its turn without saying that it finished".into(),
        Stage::Checking => match running_checks(flow) {
            names if names.is_empty() => "Waits for the checks".into(),
            names => format!("Being checked: {names}"),
        },
        Stage::Drafting => "An agent writes the commit message".into(),
        Stage::Approval => "Its changes wait for your approval".into(),
        Stage::Committing => "Commits the changes".into(),
        Stage::Clearing => "Clears its conversation".into(),
    }
}

fn running_checks(flow: &Flow) -> String {
    let running = flow.checks.iter().filter(|c| c.state == CheckState::Running);
    running.map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// How many times the checks sent it back, if they did.
pub fn round(flow: &Flow) -> Option<String> {
    (flow.round > 0).then(|| match flow.max_rounds {
        0 => format!("Round {}", flow.round),
        max => format!("Round {} of {max}", flow.round),
    })
}

/// Whether the stage says more about a session than what the session does.
pub fn leads(stage: Stage) -> bool {
    !matches!(stage, Stage::Working | Stage::Fixing | Stage::Continuing)
}

/// The stage to show instead of the state of a session. What the session
/// can't do without the user goes first.
pub fn shown_stage(session: &Session, flow: Option<&Flow>) -> Option<Stage> {
    let stage = flow.map(|flow| flow.stage).filter(|stage| leads(*stage))?;
    (session.running() && state(session) != State::Permission).then_some(stage)
}

/// What a flow is about, in a line.
pub fn title(flow: &Flow) -> String {
    match flow.task.as_deref().map(plain).filter(|task| !task.is_empty()) {
        Some(task) => first_line(&task).to_owned(),
        None => "Changes that were already there".into(),
    }
}

/// A task in a line, for the places that have no more.
pub fn task_title(task: &Task) -> String {
    first_line(&plain(&task.text)).to_owned()
}

/// The first line of a task and, for the places with room for it, what comes
/// after it without its blank lines.
pub fn title_and_rest(text: &str) -> (String, Option<String>) {
    let mut lines = text.lines().map(str::trim_end).filter(|line| !line.is_empty());
    let title = lines.next().unwrap_or_default().to_owned();
    let rest = lines.collect::<Vec<_>>().join("\n");
    (title, Some(rest).filter(|rest| !rest.is_empty()))
}

/// Claude sessions that a task can wait for.
pub fn takers(snapshot: &Snapshot, project: ProjectId) -> impl Iterator<Item = &Session> {
    let takes = move |s: &&Session| s.project == project && s.kind == SessionKind::Claude && s.running();
    snapshot.sessions.iter().filter(takes)
}

/// Whether a session can start something now.
pub fn is_free(snapshot: &Snapshot, session: &Session) -> bool {
    session.kind == SessionKind::Claude
        && session.running()
        && matches!(session.live.state, Activity::Idle | Activity::Waiting)
        && snapshot.session_flow(&session.id).is_none()
}

/// The first task of the queue that a session can take.
pub fn next_task<'a>(snapshot: &'a Snapshot, session: &Session) -> Option<&'a Task> {
    snapshot.tasks(session.project).find(|t| t.session.as_ref().is_none_or(|id| *id == session.id))
}

/// Who takes a task, if it is only one.
pub fn taker(snapshot: &Snapshot, task: &Task) -> Option<String> {
    let id = task.session.as_ref()?;
    Some(match snapshot.session(id) {
        Some(session) if session.running() => label(session),
        Some(session) => format!("{} (ended)", label(session)),
        None => "A session that is gone".into(),
    })
}

/// Where a task goes when it is dropped on another one, in the terms of
/// `MoveTask`, and whether it ends under it.
pub fn drop_at(tasks: &[Task], moved: i64, on: i64) -> Option<(usize, bool)> {
    let place = |id| tasks.iter().position(|t| t.id == id);
    let (from, to) = (place(moved)?, place(on)?);
    (from != to).then_some((to, from < to))
}

/// Where a task goes with one step up or down.
pub fn step(tasks: &[Task], moved: i64, down: bool) -> Option<usize> {
    let from = tasks.iter().position(|t| t.id == moved)?;
    let to = if down { from + 1 } else { from.checked_sub(1)? };
    (to < tasks.len()).then_some(to)
}

pub fn check_state(state: CheckState) -> &'static str {
    match state {
        CheckState::Pending => "Not started",
        CheckState::Running => "Running",
        CheckState::Passed => "Passed",
        CheckState::Failed => "Found problems",
        CheckState::Error => "Could not check",
    }
}

/// How the checks went, all of them together.
pub fn checks_result(checks: &[Check]) -> String {
    let count = |state| checks.iter().filter(|c| c.state == state).count();
    let all = checks.len();
    match (count(CheckState::Passed), count(CheckState::Failed), count(CheckState::Error)) {
        _ if all == 0 => "Not checked".into(),
        (passed, ..) if passed == all => match all {
            1 => format!("{} passed", checks[0].name),
            _ => "All checks passed".into(),
        },
        (_, 0, 0) => "Not all checks ran".into(),
        (_, 0, errors) => format!("{errors} of {all} checks could not run"),
        (_, failed, _) => format!("{failed} of {all} checks found problems"),
    }
}

/// What to read first goes first.
pub fn sorted_findings(check: &Check) -> Vec<&Note> {
    let mut findings: Vec<_> = check.findings.iter().collect();
    findings.sort_by_key(|note| match note.kind {
        NoteKind::Risk | NoteKind::ResultFail => 0,
        NoteKind::Handoff => 1,
        NoteKind::Info | NoteKind::ResultOk => 2,
        NoteKind::Nit => 3,
    });
    findings
}

/// The first ones, and how many more there are.
pub fn some(all: &[String], most: usize) -> String {
    let mut text = all.iter().take(most).map(String::as_str).collect::<Vec<_>>().join(", ");
    if all.len() > most {
        text.push_str(&format!(" and {} more", all.len() - most));
    }
    text
}

pub fn risks(flow: &Flow) -> usize {
    let findings = flow.checks.iter().flat_map(|c| &c.findings);
    findings.filter(|note| note.kind == NoteKind::Risk).count()
}

/// Where a risk is, if its title starts with that: `src/a.rs:3`.
pub fn risk_place(title: &str) -> Option<&str> {
    let place = title.split_whitespace().next()?.trim_end_matches(':');
    place.contains(['.', '/']).then_some(place)
}

pub fn count(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

/// What there is to approve, e.g. "3 files in api and web".
pub fn changes(repos: &[RepoChanges]) -> String {
    let changed = |repo: &&RepoChanges| !repo.files.is_empty() || repo.more_files > 0;
    let repos: Vec<_> = repos.iter().filter(changed).collect();
    let files: usize = repos.iter().map(|r| r.files.len() + r.more_files).sum();
    let place = match repos.as_slice() {
        [] => return "No changes".into(),
        [one] => one.name.clone(),
        [one, other] => format!("{} and {}", one.name, other.name),
        all => format!("{} repositories", all.len()),
    };
    format!("{} in {place}", count(files, "file"))
}

/// The files of the task, and the ones that already had their changes.
pub fn files_by_age(repo: &RepoChanges) -> (Vec<&ChangedFile>, Vec<&ChangedFile>) {
    repo.files.iter().partition(|file| file.before != Before::Yes)
}

/// How many lines were added and removed, without the zeros.
pub fn lines(lines: LineCount) -> (Option<String>, Option<String>) {
    let shown = |sign: &str, n: usize| (n > 0).then(|| format!("{sign}{n}"));
    (shown("+", lines.added), shown("−", lines.removed))
}

#[cfg(test)]
pub mod tests {
    use bc_proto::{FileChange, SessionStatus};

    use super::super::tests::session;
    use super::*;

    pub fn task(id: i64, session: Option<&str>) -> Task {
        Task { id, project: 1, session: session.map(Into::into), text: format!("Do {id}"), created_at: 0 }
    }

    pub fn flow(session: &str, stage: Stage) -> Flow {
        Flow {
            id: session.into(),
            session: Some(session.into()),
            agent: None,
            plan: None,
            project: 1,
            task: Some("Fix the **login**\nAnd its test".into()),
            stage,
            revision: 7,
            since: 3,
            summary: None,
            round: 0,
            max_rounds: 2,
            checks: vec![],
            dismissed: vec![],
            reason: None,
            repos: vec![],
        }
    }

    pub fn check(name: &str, state: CheckState) -> Check {
        Check {
            name: name.into(),
            group: 0,
            agent: None,
            state,
            summary: None,
            findings: vec![],
            unread: vec![],
            denied: vec![],
        }
    }

    pub fn note(id: i64, kind: NoteKind) -> Note {
        Note {
            id,
            project: 1,
            session: None,
            agent: None,
            author: "review".into(),
            kind,
            title: format!("Note {id}"),
            body: "More".into(),
            at: 0,
        }
    }

    pub fn file(path: &str, before: Before) -> ChangedFile {
        let lines = Some(LineCount { added: 2, removed: 1 });
        ChangedFile { path: path.into(), change: FileChange::Modified, lines, before }
    }

    pub fn repo(name: &str, files: Vec<ChangedFile>) -> RepoChanges {
        RepoChanges {
            root: format!("/work/{name}").into(),
            name: name.into(),
            branch: Some("main".into()),
            message: format!("fix({name}): login"),
            files,
            more_files: 0,
            made: vec![],
            traces: vec![],
            commit: None,
        }
    }

    #[test]
    fn a_flow_is_called_like_the_first_line_of_its_task() {
        let mut flow = flow("a", Stage::Working);
        assert_eq!(title(&flow), "Fix the login");
        flow.task = None;
        assert_eq!(title(&flow), "Changes that were already there");
    }

    #[test]
    fn the_rest_of_a_task_has_no_blank_lines() {
        let (title, rest) = title_and_rest("\nFix it\n\n- one\n\n- two\n");
        assert_eq!((title.as_str(), rest.as_deref()), ("Fix it", Some("- one\n- two")));
        assert_eq!(title_and_rest("Fix it"), ("Fix it".into(), None));
    }

    #[test]
    fn fixing_says_who_found_what_to_fix() {
        let mut flow = flow("a", Stage::Fixing);
        assert_eq!((stage_sentence(&flow).as_str(), round(&flow)), ("Fixes what you asked for", None));
        flow.round = 1;
        assert_eq!(stage_sentence(&flow), "Fixes what the checks found");
        assert_eq!(round(&flow).as_deref(), Some("Round 1 of 2"));
    }

    #[test]
    fn a_long_list_is_cut() {
        let all = ["a", "b", "c"].map(str::to_owned);
        assert_eq!((some(&all, 3), some(&all, 1)), ("a, b, c".into(), "a and 2 more".into()));
    }

    #[test]
    fn checking_names_the_checks_that_run() {
        let mut flow = flow("a", Stage::Checking);
        assert_eq!(stage_sentence(&flow), "Waits for the checks");
        flow.checks = vec![check("review", CheckState::Running), check("tests", CheckState::Pending)];
        assert_eq!(stage_sentence(&flow), "Being checked: review");
    }

    #[test]
    fn the_stage_of_a_flow_covers_all_but_a_permission() {
        let checking = flow("a", Stage::Checking);
        let shown = |activity, flow: &Flow| shown_stage(&session("a", 1, activity), Some(flow));
        assert_eq!(shown(Activity::Waiting, &checking), Some(Stage::Checking));
        assert_eq!(shown(Activity::Permission, &checking), None);
        assert_eq!(shown(Activity::Working, &flow("a", Stage::Working)), None);
        assert_eq!(shown_stage(&session("a", 1, Activity::Waiting), None), None);
    }

    #[test]
    fn a_session_is_free_until_it_has_something_to_do() {
        let mut snapshot = Snapshot { flows: vec![flow("busy", Stage::Checking)], ..Snapshot::default() };
        let ended = Session { status: SessionStatus::Interrupted, ..session("e", 1, Activity::Idle) };
        let shell = Session { kind: SessionKind::Shell, ..session("s", 1, Activity::Idle) };
        for (session, free) in [
            (session("a", 1, Activity::Idle), true),
            (session("a", 1, Activity::Waiting), true),
            (session("a", 1, Activity::Working), false),
            (session("busy", 1, Activity::Idle), false),
            (ended.clone(), false),
            (shell.clone(), false),
        ] {
            assert_eq!(is_free(&snapshot, &session), free, "{session:?}");
        }
        snapshot.sessions = vec![ended, shell, session("a", 1, Activity::Working)];
        let ids: Vec<_> = takers(&snapshot, 1).map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["a"]);
    }

    #[test]
    fn the_next_task_skips_the_ones_of_other_sessions() {
        let sessions = vec![session("a", 1, Activity::Idle)];
        let mut snapshot =
            Snapshot { sessions, tasks: vec![task(1, Some("b")), task(2, None)], ..Snapshot::default() };
        let next = |snapshot: &Snapshot, id: &str| {
            next_task(snapshot, &session(id, 1, Activity::Idle)).map(|task| task.id)
        };
        assert_eq!((next(&snapshot, "a"), next(&snapshot, "b")), (Some(2), Some(1)));
        snapshot.tasks.pop();
        assert_eq!(next(&snapshot, "a"), None);
        assert_eq!(taker(&snapshot, &task(1, Some("a"))).as_deref(), Some("Claude"));
        assert_eq!(taker(&snapshot, &task(1, Some("b"))).as_deref(), Some("A session that is gone"));
        assert_eq!(taker(&snapshot, &task(1, None)), None);
    }

    #[test]
    fn a_dropped_task_takes_the_place_of_the_one_under_it() {
        let tasks = [1, 2, 3].map(|id| task(id, None));
        assert_eq!(drop_at(&tasks, 1, 3), Some((2, true)));
        assert_eq!(drop_at(&tasks, 3, 1), Some((0, false)));
        assert_eq!(drop_at(&tasks, 2, 2), None);
        assert_eq!(drop_at(&tasks, 9, 2), None);
        assert_eq!((step(&tasks, 1, false), step(&tasks, 1, true)), (None, Some(1)));
        assert_eq!((step(&tasks, 3, false), step(&tasks, 3, true)), (Some(1), None));
    }

    #[test]
    fn the_checks_are_told_in_one_line() {
        use CheckState::*;
        for (states, text) in [
            (vec![], "Not checked"),
            (vec![Passed], "x passed"),
            (vec![Passed, Passed], "All checks passed"),
            (vec![Passed, Failed, Pending], "1 of 3 checks found problems"),
            (vec![Passed, Error], "1 of 2 checks could not run"),
            (vec![Passed, Pending], "Not all checks ran"),
        ] {
            let checks: Vec<_> = states.into_iter().map(|state| check("x", state)).collect();
            assert_eq!(checks_result(&checks), text);
        }
    }

    #[test]
    fn risks_are_read_first() {
        let mut check = check("review", CheckState::Failed);
        check.findings = vec![note(1, NoteKind::Nit), note(2, NoteKind::Info), note(3, NoteKind::Risk)];
        let ids: Vec<_> = sorted_findings(&check).iter().map(|note| note.id).collect();
        assert_eq!(ids, [3, 2, 1]);
        assert_eq!(risks(&Flow { checks: vec![check], ..flow("a", Stage::Approval) }), 1);
    }

    #[test]
    fn changes_are_counted_with_the_ones_that_are_not_listed() {
        let api = RepoChanges { more_files: 4, ..repo("api", vec![file("a", Before::No)]) };
        let web = repo("web", vec![file("b", Before::No)]);
        assert_eq!(changes(&[]), "No changes");
        assert_eq!(changes(&[web.clone(), repo("infra", vec![])]), "1 file in web");
        assert_eq!(changes(&[api.clone(), web.clone()]), "6 files in api and web");
        assert_eq!(changes(&[api.clone(), web, api]), "11 files in 3 repositories");
    }

    #[test]
    fn a_risk_says_its_place_first() {
        assert_eq!(risk_place("src/a.rs:3 it leaks"), Some("src/a.rs:3"));
        assert_eq!(risk_place("a.rs:3: it leaks"), Some("a.rs:3"));
        assert_eq!(risk_place("it leaks in a.rs"), None);
    }
}
