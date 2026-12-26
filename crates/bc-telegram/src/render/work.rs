//! What waits for a decision of the user, with what they need to take it.

use bc_domain::approval;
use bc_domain::waits::{self, flow, plan};
use bc_proto::{
    Agent, Before, Check, CheckState, Flow, NoteKind, Plan, PlanStatus, RepoChanges, RepoCommit, StageKind,
};

use super::LIMIT;
use super::inline::marks;
use super::text::{clip, literal, one_line, prose, truncate, units};

const FILES: usize = 25;
const RISKS: usize = 5;
const STAGES: usize = 25;
/// Lines of a terminal, from the bottom.
const SCREEN_LINES: usize = 25;
/// Lines of a patch that are shown before the file with all of it.
const PATCH_LINES: usize = 40;

fn head(title: &str) -> String {
    format!("<b>{}</b>", literal(&clip(&one_line(title), 100)))
}

/// `lines` as one message. What does not fit is cut at the end, and says so.
fn fitted(lines: &[String]) -> String {
    truncate(&lines.join("\n"), LIMIT)
}

/// Work that waits for the approval of the user: what was done, what the checks
/// said and which files changed.
pub(super) fn approval(title: &str, flow: &Flow) -> String {
    let mut lines = vec![head(title)];
    if let Some(reason) = flow.reason.as_deref().filter(|reason| !reason.trim().is_empty()) {
        lines.push(format!("⚠ {}", marks(&clip(&one_line(reason), 400), true)));
    }
    // The points to look at, when there are some: a long summary is what makes cards too long.
    let said = flow.review.as_deref().filter(|review| !review.trim().is_empty()).or(flow.summary.as_deref());
    if let Some(summary) = said.filter(|summary| !summary.trim().is_empty()) {
        lines.push(marks(&clip(summary.trim(), 700), true));
    }
    lines.push(String::new());
    lines.push(prose(&flow::checks_result(&flow.checks)));
    lines.extend(flow.checks.iter().take(8).map(check));
    let risks: Vec<_> = flow
        .checks
        .iter()
        .flat_map(|check| &check.findings)
        .filter(|note| matches!(note.kind, NoteKind::Risk | NoteKind::ResultFail))
        .collect();
    lines.extend(
        risks.iter().take(RISKS).map(|note| format!("⚠ {}", prose(&clip(&one_line(&note.title), 160)))),
    );
    more(&mut lines, risks.len(), RISKS, "risk");
    for risk in flow.dismissed.iter().take(RISKS) {
        lines.push(format!(
            "⚠ Dismissed by the agent: {} — {}",
            prose(&clip(&one_line(&risk.title), 120)),
            prose(&clip(&one_line(&risk.reason), 160)),
        ));
    }
    more(&mut lines, flow.dismissed.len(), RISKS, "dismissed risk");
    if flow.repos.is_empty() {
        lines.extend([String::new(), "<i>No files changed.</i>".to_owned()]);
    }
    // Shared among the repositories, so that none of them hides the others.
    let each = (FILES / flow.repos.len().max(1)).max(3);
    for repo in &flow.repos {
        lines.push(String::new());
        lines.extend(files(repo, each));
    }
    fitted(&lines)
}

fn more(lines: &mut Vec<String>, all: usize, shown: usize, what: &str) {
    if all > shown {
        lines.push(format!("<i>and {} more</i>", flow::count(all - shown, what)));
    }
}

fn check(check: &Check) -> String {
    let mark = match check.state {
        CheckState::Passed => "✓",
        CheckState::Failed => "✗",
        CheckState::Error => "!",
        CheckState::Pending | CheckState::Running => "…",
    };
    let mut line = format!("{mark} {}", literal(&clip(&one_line(&check.name), 40)));
    if let Some(summary) = &check.summary {
        line.push_str(&format!(": {}", prose(&clip(&waits::plain(&one_line(summary)), 160))));
    }
    if !check.unread.is_empty() {
        line.push_str(&format!(" <i>({} not read)</i>", flow::count(check.unread.len(), "file")));
    }
    line
}

fn files(repo: &RepoChanges, most: usize) -> Vec<String> {
    let mut title = format!("<b>{}</b>", literal(&clip(&one_line(&repo.name), 60)));
    if let Some(branch) = &repo.branch {
        title.push_str(&format!(" · {}", literal(&clip(branch, 60))));
    }
    if let Some(commit) = &repo.commit {
        title.push_str(&format!(" · committed {}", literal(&clip(commit, 9))));
        return vec![title];
    }
    let mut lines = vec![title];
    if !repo.made.is_empty() {
        lines.push(format!("<i>{} made during the task</i>", flow::count(repo.made.len(), "commit")));
    }
    // The work first: what was there before is not committed.
    let (old, new): (Vec<_>, Vec<_>) = repo.files.iter().partition(|file| file.before == Before::Yes);
    for file in new.iter().take(most) {
        let mut line = String::new();
        if let Some(count) = file.lines {
            let (added, removed) = flow::lines(count);
            line = [added, removed].into_iter().flatten().collect::<Vec<_>>().join(" ");
            line.push_str(if line.is_empty() { "" } else { " " });
        }
        line.push_str(&format!("<code>{}</code>", literal(&clip(&file.path, 120))));
        if approval::file_traces(repo, &file.path).next().is_some() {
            line.push_str(" ⚠ names better-code or an AI");
        }
        lines.push(line);
    }
    let hidden = new.len().saturating_sub(most) + repo.more_files;
    if hidden > 0 {
        lines.push(format!("<i>and {}</i>", flow::count(hidden, "more file")));
    }
    if !old.is_empty() {
        let count = flow::count(old.len(), "file");
        lines.push(format!("<i>Left out: {count} that had already changed before the task</i>"));
    }
    if approval::branch_traces(repo).next().is_some() {
        lines.push("⚠ The name of the branch names better-code or an AI".to_owned());
    }
    lines
}

/// A session that ended its turn without saying that it finished.
pub(super) fn stopped(title: &str, flow: &Flow, said: Option<&str>) -> String {
    let why = flow.reason.clone().unwrap_or_else(|| format!("{}.", flow::stage_sentence(flow)));
    let mut lines = vec![head(title), marks(&clip(why.trim(), 500), true)];
    if let Some(said) = said.filter(|said| !said.trim().is_empty()) {
        lines.push(format!("<blockquote>{}</blockquote>", prose(&clip(&one_line(said), 600))));
    }
    fitted(&lines)
}

/// A plan to start, with its stages, or what failed in one that runs.
pub(super) fn plan(p: &Plan) -> String {
    let mut lines = vec![head(p.label())];
    if p.status != PlanStatus::Draft {
        lines.push(prose(&clip(&plan::wait_message(p), 2_000)));
        return fitted(&lines);
    }
    if !p.spec.description.trim().is_empty() {
        lines.push(marks(&clip(p.spec.description.trim(), 600), true));
    }
    lines.extend([String::new(), format!("<b>{}</b>", flow::count(p.spec.stages.len(), "stage"))]);
    for (i, stage) in p.spec.stages.iter().take(STAGES).enumerate() {
        let title = if stage.title.is_empty() { &stage.id } else { &stage.title };
        let mut line = format!("{}. {}", i + 1, literal(&clip(&one_line(title), 80)));
        if stage.kind == StageKind::Checkpoint {
            line.push_str(" <i>(only checks)</i>");
        }
        if !stage.folders.is_empty() {
            line.push_str(&format!(" · {}", literal(&clip(&stage.folders.join(", "), 60))));
        }
        if !stage.depends_on.is_empty() {
            let after: Vec<&str> = stage.depends_on.iter().map(|id| plan::title(p, id)).collect();
            line.push_str(&format!(" · <i>after {}</i>", literal(&clip(&after.join(", "), 80))));
        }
        lines.push(line);
    }
    more(&mut lines, p.spec.stages.len(), STAGES, "stage");
    if !p.spec.finish.is_empty() {
        let steps: Vec<&str> = p.spec.finish.iter().map(|kind| plan::step_name(*kind)).collect();
        lines.extend([String::new(), format!("At the end: {}", prose(&steps.join(", ")))]);
    }
    fitted(&lines)
}

/// An agent that can't go on: why, and the last thing it did.
pub(super) fn agent(title: &str, agent: &Agent) -> String {
    let mut lines = vec![head(title)];
    lines.push(prose(&clip(&waits::agent_problem(agent).unwrap_or_default(), 1_000)));
    match agent.doing.as_deref().filter(|doing| !doing.trim().is_empty()) {
        Some(doing) => {
            lines.push(format!("Last activity: <code>{}</code>", literal(&clip(&one_line(doing), 400))));
        }
        None => lines.push("<i>It has shown no activity.</i>".to_owned()),
    }
    fitted(&lines)
}

const MESSAGE: usize = LIMIT - 600;

pub(super) fn shows_whole(message: &str) -> bool {
    let message = message.trim();
    fit(message, MESSAGE).len() == message.len()
}

/// The commit of a repository, before the user approves it.
pub(super) fn commit(repo: &RepoChanges, commit: &RepoCommit) -> String {
    let name = literal(&clip(&one_line(&repo.name), 60));
    let branch = repo.branch.as_deref().map(|b| format!(" · {}", literal(&clip(b, 60)))).unwrap_or_default();
    let mut lines = vec![format!("Commit in <b>{name}</b>{branch}")];
    let message = commit.message.trim();
    let after = "Reply to this message to change it.";
    if message.is_empty() {
        lines.push("⚠ It has no message: reply to this message to write it.".to_owned());
        return fitted(&lines);
    }
    let shown = fit(message, MESSAGE);
    lines.push(format!("<pre>{}</pre>", literal(shown)));
    if shown.len() < message.len() {
        lines.push("⚠ This is only its beginning: it is too long to approve it from here.".to_owned());
    }
    if approval::message_traces(repo, message).next().is_some() {
        lines.push("⚠ The message names better-code or an AI: it will be refused.".to_owned());
    }
    let all = repo.files.len() + repo.more_files;
    lines.push(format!("<i>{}</i>", flow::count(all.saturating_sub(commit.leave_out.len()), "file")));
    if !commit.leave_out.is_empty() {
        let count = flow::count(commit.leave_out.len(), "file");
        lines.push(format!("<i>Left out: {count} that had already changed before the task</i>"));
    }
    lines.push(after.to_owned());
    fitted(&lines)
}

/// An approval without anything to commit.
pub(super) fn approve(title: &str, commits: bool) -> String {
    let what = if commits { "There is nothing to commit." } else { "This project does not commit." };
    fitted(&[head(title), format!("Approve this work? {what}")])
}

/// The beginning of `text` that, once escaped, takes at most `max` units.
fn fit(text: &str, max: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += units(&literal(c.encode_utf8(&mut [0; 4])));
        if used > max {
            return &text[..at];
        }
    }
    text
}

/// The beginning of the patches: the files that come after have all of them.
pub(super) fn diff(title: &str, patches: &[(String, String)]) -> String {
    let mut lines = vec![head(title)];
    if patches.iter().all(|(_, patch)| patch.trim().is_empty()) {
        lines.push("<i>There is nothing to commit.</i>".to_owned());
        return fitted(&lines);
    }
    let each = (LIMIT - 400) / patches.len().max(1);
    let rows = (PATCH_LINES / patches.len().max(1)).max(8);
    for (name, patch) in patches.iter().filter(|(_, patch)| !patch.trim().is_empty()) {
        let title = format!("<b>{}</b>", literal(&clip(&one_line(name), 60)));
        let Some(room) = each.checked_sub(units(&title) + 60).filter(|room| *room > 80) else { continue };
        let first: String = patch.lines().take(rows).map(|line| clip(line, 160) + "\n").collect();
        let shown = fit(first.trim_end(), room);
        lines.push(title);
        lines.push(format!("<pre>{}</pre>", literal(shown)));
        if shown != patch.trim_end() {
            lines.push("<i>It goes on in the file.</i>".to_owned());
        }
    }
    fitted(&lines)
}

/// The bottom of a terminal, without frames or empty lines.
pub(super) fn screen(said: Option<&str>, who: &str, text: &str) -> String {
    let mut lines = vec![];
    lines.extend(said.map(|said| marks(said, true)));
    lines.push(head(who));
    let frame = |c: char| matches!(c, '\u{2500}'..='\u{259F}');
    let clean = |line: &str| line.replace(frame, " ").trim_end().to_owned();
    let rows: Vec<String> = text.lines().map(clean).filter(|line| !line.trim().is_empty()).collect();
    if rows.is_empty() {
        lines.push("<i>The screen is empty.</i>".to_owned());
        return fitted(&lines);
    }
    let mut room = LIMIT - lines.iter().map(|line| units(line) + 1).sum::<usize>() - 20;
    // From the bottom: what is newest matters most.
    let mut shown: Vec<String> = vec![];
    for row in rows.iter().rev().take(SCREEN_LINES) {
        let row = literal(&clip(row, 300));
        let Some(left) = room.checked_sub(units(&row) + 1) else { break };
        room = left;
        shown.push(row);
    }
    shown.reverse();
    lines.push(format!("<pre>{}</pre>", shown.join("\n")));
    fitted(&lines)
}
