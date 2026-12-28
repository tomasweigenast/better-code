//! What happens with a change from its task to its commits. It is told what
//! happened, and says what to do next.

use anyhow::{Result, bail, ensure};
use bc_proto::{
    AgentStatus, Before, Check, CheckState, ChecksDecision, Dismissed, Flow, FlowId, Note, NoteKind, PlanRef,
    ProjectConfig, ProjectId, QuestionId, RepoChanges, RepoCommit, SessionChecks, SessionId, Stage, Step,
    StepKind,
};
use serde::{Deserialize, Serialize};

const UNRESOLVED: &str = "The checks still find problems after the last round of corrections.";
const SKIPPED: &str = "The checks were skipped.";
const UNDECIDED: &str = "The agent did not say whether the checks have to run.";
const UNSEEN: &str = "These changes were already there: nobody has seen them yet.";
const MIXED: &str = "Some files had other changes from before the task.";
const TRACES: &str = "Something in these changes tells that better-code or an AI was there.";
const DISMISSED: &str = "The agent says that some of the risks are not real: see why below.";
const DENIED: &str = "Some checks were not allowed to do all that they tried: see what below.";
const ENDED: &str = "The session ended before it finished.";
const LATE: &str = "It changed since you saw it: look at it again.";

/// Something that the session has to be told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Message {
    Task(String),
    /// What these checks found.
    Fix {
        checks: Vec<String>,
        findings: String,
    },
    /// Empty if the user did not say why.
    Reject(String),
    /// Its turn was cut.
    Continue,
    /// The user leaves it to the session whether the checks run.
    Decide,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Send(Message),
    /// Runs these checks, and tells what came out of each one.
    Check(Vec<Step>),
    /// The first checks begin: there is time to compact the session.
    Compact,
    /// What worked for the flow until now is not needed any more.
    StopAgents,
    /// Finds out what changed and, with `messages`, how to call it.
    Draft {
        messages: bool,
    },
    Commit(Vec<RepoCommit>),
    Clear,
    /// The session takes the next task, or is done if there is none.
    Next,
    Done,
}

/// What came out of a check. See [`Check`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub state: CheckState,
    /// Its own verdict was ok, whatever it found.
    pub approved: bool,
    pub summary: Option<String>,
    pub findings: Vec<Note>,
    pub unread: Vec<String>,
    pub denied: Vec<String>,
}

impl Outcome {
    /// It could not check.
    pub fn error(why: String) -> Self {
        Self { state: CheckState::Error, summary: Some(why), ..Self::default() }
    }
}

/// What comes after a turn that is about work that had finished.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Interrupted {
    /// The checks, from the start.
    Checks,
    /// The approval that a follow-up interrupted, if nothing changed.
    Approval,
    /// The commit messages that a follow-up interrupted, if nothing changed.
    Drafting,
    /// The user is asked whether the checks run.
    Ask,
    /// What the session says about the checks: the user left it to it.
    Decide,
    /// No checks, and why the session says so.
    Skip(String),
}

/// The user wrote to the session after it had finished, and its turn is not
/// over.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Talk {
    /// The session changed files, and did not say what that means for the checks.
    edited: bool,
}

/// A risk that the user answered. Nothing stops the work again for it: not
/// the checks of the same flow, nor those of the other stages of a plan. Only
/// the user settles one, by approving it or by answering in the approval; an
/// agent can only refer to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settled {
    /// Written in the title of a note that is this risk again.
    pub id: String,
    /// The file that the note starts with, as it is written.
    pub place: String,
    /// The words of the title, normalized.
    pub text: String,
    /// The title as it was first written.
    pub title: String,
    /// What the user said: `approved`, or their own words.
    pub answer: String,
}

/// The parts of a note's title that identify a risk.
struct Parts {
    place: String,
    text: String,
    ids: Vec<String>,
}

impl Parts {
    /// Whether they are of this risk again. With its id, the file may be written
    /// by its name only, or not at all; with the words, the same file exactly.
    fn are(&self, id: &str, place: &str, text: &str) -> bool {
        let by_id = self.ids.contains(&id.to_lowercase())
            && (self.place.is_empty() || file_name(&self.place) == file_name(place));
        by_id || (self.text == text && self.place == place)
    }
}

fn is_id(word: &str) -> bool {
    word.len() == 7 && word.starts_with(['R', 'r']) && word[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn parts(title: &str) -> Parts {
    let (mut place, mut ids, mut words) = (None, vec![], vec![]);
    for word in title.split_whitespace() {
        if is_id(word) {
            ids.push(word.to_lowercase());
        } else if let Some(path) = place.is_none().then(|| path_of(word)).flatten() {
            place = Some(path);
        } else {
            words.push(word);
        }
    }
    let text = words.join(" ").to_lowercase();
    let text =
        text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    Parts { place: place.unwrap_or_default(), text, ids }
}

/// The file of a word such as `api/billing.py:12`, with or without the quotes
/// and the line. Other words with a colon are not files.
fn path_of(word: &str) -> Option<String> {
    let word = word.trim_matches(|c| "`'\"*()[]".contains(c));
    let (path, line) = word.split_once(':').unwrap_or((word, ""));
    let path = path.trim_matches(|c| "`'\"*".contains(c)).trim_end_matches(|c| ",.;!?".contains(c));
    let line = line.trim_matches(|c| "`'\"*:,.;!?".contains(c));
    let shaped = !path.is_empty()
        && (path.contains('/') || path.contains('.'))
        && path.chars().all(|c| c.is_alphanumeric() || "/._-".contains(c));
    (shaped && (line.is_empty() || line.chars().all(|c| c.is_ascii_digit()))).then(|| path.to_lowercase())
}

/// The last part of a file: `api/billing.py` is `billing.py`.
fn file_name(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or(place)
}

/// The id of the risk that a note says.
fn risk_id(note: &Note) -> String {
    let found = parts(&note.title);
    id_of(&found.place, &found.text)
}

/// The id of a risk: the same words in the same file always get the same one.
fn id_of(place: &str, text: &str) -> String {
    // FNV-1a: stable across runs, unlike the std hashers.
    let hash = format!("{place}|{text}")
        .bytes()
        .fold(0xcbf2_9ce4_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    format!("R{:06x}", hash & 0x00ff_ffff)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    flow: Flow,
    /// The checks as they were when they started.
    steps: Vec<Vec<Step>>,
    group: usize,
    /// What the user said after the session had finished.
    follow_ups: Vec<String>,
    /// The session finished, and its turn is about to end.
    ready: bool,
    /// What the session was not told yet, as far as we know.
    unsent: Option<Message>,
    /// What the session does, in case it stops in the middle.
    turn: Stage,
    interrupted: Option<Interrupted>,
    /// While it is there, what the checks find waits for the end of the turn.
    #[serde(default)]
    talk: Option<Talk>,
    /// Why this cannot be approved without the user.
    doubts: Option<String>,
    /// The risks that the user answered, in this flow and those before it.
    #[serde(default)]
    settled: Vec<Settled>,
    /// The questions that were asked about risks, and the answer that settles them.
    #[serde(default)]
    asked: Vec<Asked>,
    /// The checks whose verdict is that a test fails.
    #[serde(default)]
    failing: Vec<String>,
}

/// A question about risks. Only the answer to `option` settles them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub question: QuestionId,
    /// The option that accepts the risks: the last one.
    pub option: usize,
    pub risks: Vec<Settled>,
}

impl Machine {
    fn new(id: FlowId, project: ProjectId, task: Option<String>) -> Self {
        let flow = Flow {
            id,
            session: None,
            agent: None,
            plan: None,
            project,
            task,
            stage: Stage::Working,
            revision: 1,
            since: 0,
            summary: None,
            review: None,
            round: 0,
            max_rounds: 0,
            checks: vec![],
            dismissed: vec![],
            reason: None,
            repos: vec![],
        };
        Self {
            flow,
            steps: vec![],
            group: 0,
            follow_ups: vec![],
            ready: false,
            unsent: None,
            turn: Stage::Working,
            interrupted: None,
            talk: None,
            doubts: None,
            settled: vec![],
            asked: vec![],
            failing: vec![],
        }
    }

    /// The session gets a task.
    pub fn start(session: SessionId, project: ProjectId, task: String) -> (Self, Vec<Action>) {
        let mut machine = Self::of_session(session, project, Some(task.clone()));
        let actions = machine.send(Stage::Working, Message::Task(task));
        (machine, actions)
    }

    fn of_session(session: SessionId, project: ProjectId, task: Option<String>) -> Self {
        let mut machine = Self::new(session.clone(), project, task);
        machine.flow.session = Some(session);
        machine
    }

    /// A stage of a plan. Who does it is not up to the machine.
    /// `settled` are the risks that the plan already has answered.
    pub fn stage(
        stage: PlanRef,
        project: ProjectId,
        task: String,
        settled: Vec<Settled>,
    ) -> (Self, Vec<Action>) {
        let mut machine = Self::new(stage.flow(), project, Some(task.clone()));
        machine.flow.plan = Some(stage);
        machine.settled = settled;
        let actions = machine.send(Stage::Working, Message::Task(task));
        (machine, actions)
    }

    /// A stage that only checks what others did.
    pub fn checkpoint(
        stage: PlanRef,
        project: ProjectId,
        about: String,
        config: &ProjectConfig,
        settled: Vec<Settled>,
    ) -> (Self, Vec<Action>) {
        let mut machine = Self::new(stage.flow(), project, Some(about));
        machine.flow.plan = Some(stage);
        machine.settled = settled;
        machine.ready = true;
        let actions = machine.finished(config);
        (machine, actions)
    }

    /// Work that was not a task, and is finished. Its checks begin when the turn
    /// of the session ends. The user has to see it: it is not known what is new.
    pub fn adopt(session: SessionId, project: ProjectId, summary: &str, review: Option<&str>) -> Self {
        let mut machine = Self::of_session(session, project, None);
        machine.flow.summary = some(summary);
        machine.flow.review = review.and_then(some);
        machine.ready = true;
        machine
    }

    /// The same when it is the session who says so: the user is asked before the
    /// checks run.
    pub fn volunteer(session: SessionId, project: ProjectId, summary: &str, review: Option<&str>) -> Self {
        let mut machine = Self::adopt(session, project, summary, review);
        machine.interrupted = Some(Interrupted::Ask);
        machine
    }

    pub fn flow(&self) -> &Flow {
        &self.flow
    }

    /// For what does not change where it is.
    pub fn flow_mut(&mut self) -> &mut Flow {
        &mut self.flow
    }

    /// What the session was asked, with what the user added later.
    pub fn request(&self) -> String {
        let task = self.flow.task.iter().map(String::as_str);
        task.chain(self.follow_ups.iter().map(String::as_str)).collect::<Vec<_>>().join("\n\n")
    }

    /// Whether what it does is finished, although its turn may not be over.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// What the session has to be told, if it was not.
    pub fn unsent(&self) -> Option<&Message> {
        self.unsent.as_ref()
    }

    /// Our message, if that is what this prompt of the session is.
    pub fn arriving(&self, prompt: &str) -> Option<&Message> {
        let prompt = prompt.trim();
        let ours = !prompt.is_empty() && !is_command(prompt) && Self::is_turn(self.flow.stage);
        self.unsent.as_ref().filter(|_| ours)
    }

    fn enter(&mut self, stage: Stage) {
        self.flow.stage = stage;
        self.flow.revision += 1;
        self.flow.reason = None;
    }

    /// The stages in which the session has something to do.
    fn is_turn(stage: Stage) -> bool {
        matches!(stage, Stage::Working | Stage::Fixing | Stage::Continuing)
    }

    fn send(&mut self, stage: Stage, message: Message) -> Vec<Action> {
        self.enter(stage);
        self.turn = stage;
        self.ready = false;
        self.unsent = Some(message.clone());
        vec![Action::Send(message)]
    }

    /// The session received a prompt: ours if there is one on its way, or else
    /// one of the user.
    pub fn prompted(&mut self, prompt: &str) -> Vec<Action> {
        if self.arriving(prompt).is_some() {
            self.unsent = None;
            return vec![];
        }
        let prompt = prompt.trim();
        if prompt.is_empty() || is_command(prompt) {
            return vec![];
        }
        self.ready = false;
        match self.flow.stage {
            Stage::Working | Stage::Fixing => vec![],
            Stage::Continuing => {
                self.follow_ups.push(prompt.to_owned());
                if matches!(self.interrupted, Some(Interrupted::Skip(_))) {
                    // That was about the work as it was, not about what comes now.
                    self.interrupted = Some(Interrupted::Ask);
                }
                vec![]
            }
            Stage::Stopped => {
                if self.turn == Stage::Continuing {
                    self.follow_ups.push(prompt.to_owned());
                }
                // Its problem was solved, if it ended.
                self.unsent = None;
                self.enter(self.turn);
                vec![]
            }
            // They go on: the session says if they should not.
            Stage::Checking => {
                self.follow_ups.push(prompt.to_owned());
                self.talk.get_or_insert_default();
                vec![]
            }
            Stage::Drafting => {
                self.follow_up(prompt, Interrupted::Drafting);
                vec![Action::StopAgents]
            }
            Stage::Approval => {
                self.follow_up(prompt, Interrupted::Approval);
                vec![]
            }
            Stage::AskChecks => {
                self.follow_up(prompt, Interrupted::Ask);
                vec![]
            }
            // It is already approved.
            Stage::Committing | Stage::Clearing => vec![],
        }
    }

    fn follow_up(&mut self, prompt: &str, interrupted: Interrupted) {
        self.follow_ups.push(prompt.to_owned());
        self.talk = Some(Talk::default());
        self.continue_to(interrupted);
    }

    /// The session goes on with its turn, and then comes this.
    fn continue_to(&mut self, next: Interrupted) {
        self.interrupted = Some(next);
        self.turn = Stage::Continuing;
        self.enter(Stage::Continuing);
    }

    /// Whether the user wrote to the session while its checks run, and it has
    /// not ended that turn.
    pub fn is_talking(&self) -> bool {
        self.flow.stage == Stage::Checking && self.talk.is_some()
    }

    /// An agent wrote to the session. It is not a request of the user, and
    /// changes nothing by itself; but what the session edits for it while the
    /// checks run is not what they looked at.
    pub fn mailed(&mut self) {
        if self.flow.stage == Stage::Checking {
            self.talk.get_or_insert_default();
        }
    }

    /// The session changed a file.
    pub fn edited(&mut self) {
        if let Some(talk) = &mut self.talk {
            talk.edited = true;
        }
    }

    /// What the session does with its checks, `why` if it skips them.
    pub fn session_checks(&mut self, how: SessionChecks, why: &str) -> Result<Vec<Action>> {
        let talking = self.is_talking();
        let decides = self.flow.stage == Stage::Continuing
            && matches!(
                self.interrupted,
                Some(Interrupted::Decide | Interrupted::Checks | Interrupted::Skip(_))
            );
        ensure!(
            talking || decides,
            "only while the checks run and the user writes to you, or when the user leaves it to you"
        );
        let next = match how {
            SessionChecks::Keep => {
                ensure!(talking, "no check runs now: use `bcode checks run` or `bcode checks skip`");
                self.talk = Some(Talk::default());
                return Ok(vec![]);
            }
            SessionChecks::Run => Interrupted::Checks,
            SessionChecks::Skip => {
                let why = why.trim();
                ensure!(!why.is_empty(), "say why the checks are not needed: the user sees it");
                Interrupted::Skip(why.to_owned())
            }
        };
        if !talking {
            self.interrupted = Some(next);
            return Ok(vec![]);
        }
        self.continue_to(next);
        Ok(self.halt_checks())
    }

    /// The checks that run stop where they are.
    fn halt_checks(&mut self) -> Vec<Action> {
        self.talk = None;
        for check in self.flow.checks.iter_mut().filter(|check| check.state == CheckState::Running) {
            check.state = CheckState::Pending;
        }
        vec![Action::StopAgents]
    }

    /// The session said that it finished. `review` replaces the last one: a
    /// round without it has none.
    pub fn ready(&mut self, summary: &str, review: Option<&str>) -> Result<Vec<Action>> {
        match self.flow.stage {
            Stage::Working | Stage::Fixing | Stage::Continuing | Stage::Stopped => {
                self.finish(summary, review);
                Ok(vec![])
            }
            // There is something new to check.
            Stage::Checking if self.talk.is_some() => {
                let actions = self.session_checks(SessionChecks::Run, "")?;
                self.finish(summary, review);
                Ok(actions)
            }
            Stage::Checking | Stage::Drafting => bail!("the checks are already running"),
            Stage::AskChecks => bail!("the user already has to say whether the checks run"),
            Stage::Approval => bail!("the work already waits for the user's approval"),
            Stage::Committing | Stage::Clearing => bail!("the work was already approved"),
        }
    }

    fn finish(&mut self, summary: &str, review: Option<&str>) {
        self.flow.summary = some(summary);
        self.flow.review = review.and_then(some);
        self.ready = true;
        // Whoever finished was told what to do.
        self.unsent = None;
    }

    /// Whether the turn that ended is not the end of the work: the session
    /// still runs background work of its own, and Claude Code starts a new turn
    /// when it ends. Nothing is judged, and no round is used, until then. A
    /// session that said that it finished does not wait for it.
    pub fn waits_on_background(&self) -> bool {
        !self.ready && Self::is_turn(self.flow.stage)
    }

    /// The turn of the session ended. `changed` is whether the files are not
    /// the ones of the last approval.
    pub fn turn_ended(&mut self, changed: bool, config: &ProjectConfig) -> Vec<Action> {
        let stage = self.flow.stage;
        if self.is_talking() {
            return self.talk_ended(config);
        }
        let is_over = match self.ready {
            true => Self::is_turn(stage) || stage == Stage::Stopped,
            // The end of a turn from before our message says nothing.
            false => Self::is_turn(stage) && self.unsent.is_none(),
        };
        if !is_over {
            return vec![];
        }
        let edited = self.talk.take().is_some_and(|talk| talk.edited);
        match self.interrupted.clone() {
            Some(Interrupted::Checks) => return self.finished(config),
            Some(Interrupted::Skip(why)) => return self.skip(Some(&why), config),
            Some(Interrupted::Decide) if !self.ready => return self.ask(Some(UNDECIDED)),
            // It was only a question.
            Some(Interrupted::Approval) if !changed => {
                (self.ready, self.interrupted) = (false, None);
                self.enter(Stage::Approval);
                self.flow.reason = self.doubts.clone();
            }
            Some(Interrupted::Drafting) if !edited && !self.ready => {
                let doubts = self.doubts.take();
                return self.draft(doubts, config);
            }
            Some(Interrupted::Approval | Interrupted::Drafting | Interrupted::Ask)
                if config.checks.iter().any(|group| !group.is_empty()) =>
            {
                return self.ask(None);
            }
            _ if self.ready => return self.finished(config),
            _ => self.enter(Stage::Stopped),
        }
        vec![]
    }

    /// The turn in which the session answered the user while its checks run.
    fn talk_ended(&mut self, config: &ProjectConfig) -> Vec<Action> {
        if self.talk.take().is_some_and(|talk| talk.edited) {
            let actions = self.halt_checks();
            self.ask(None);
            return actions;
        }
        // They may have ended meanwhile.
        self.judge_group(config)
    }

    /// The user says what to do with the checks.
    fn ask(&mut self, reason: Option<&str>) -> Vec<Action> {
        (self.ready, self.interrupted, self.talk) = (false, None, None);
        self.turn = Stage::Continuing;
        self.enter(Stage::AskChecks);
        self.flow.reason = reason.map(str::to_owned);
        vec![]
    }

    fn finished(&mut self, config: &ProjectConfig) -> Vec<Action> {
        if self.turn == Stage::Continuing {
            // It is other work: it gets all the rounds.
            self.flow.round = 0;
        }
        self.run_checks(config)
    }

    /// The process of the session is gone.
    pub fn session_ended(&mut self, config: &ProjectConfig) -> Vec<Action> {
        if self.is_talking() {
            return self.talk_ended(config);
        }
        self.stopped(ENDED);
        vec![]
    }

    /// Whoever does it cannot go on, or was not told what to do.
    pub fn stopped(&mut self, reason: &str) {
        if Self::is_turn(self.flow.stage) {
            self.enter(Stage::Stopped);
            self.flow.reason = Some(reason.to_owned());
        }
    }

    /// The user stops the work wherever it is. What was finished still is.
    pub fn pause(&mut self, reason: &str) -> Result<Vec<Action>> {
        match self.flow.stage {
            Stage::Committing | Stage::Clearing => bail!("it is being committed: wait a moment"),
            Stage::AskChecks | Stage::Checking | Stage::Drafting | Stage::Approval => self.ready = true,
            Stage::Working | Stage::Fixing | Stage::Continuing | Stage::Stopped => {}
        }
        self.talk = None;
        self.enter(Stage::Stopped);
        self.flow.reason = some(reason);
        Ok(vec![Action::StopAgents])
    }

    /// Goes on with work that stopped, maybe with another task.
    pub fn go_on(&mut self, task: Option<String>, config: &ProjectConfig) -> Vec<Action> {
        if self.flow.stage != Stage::Stopped {
            return vec![];
        }
        if let Some(task) = task.filter(|task| self.flow.task.as_ref() != Some(task)) {
            self.flow.task = Some(task.clone());
            self.flow.round = 0;
            (self.interrupted, self.talk) = (None, None);
            return self.send(Stage::Working, Message::Task(task));
        }
        if self.ready {
            return self.finished(config);
        }
        let message = self.unsent.clone().unwrap_or(Message::Continue);
        self.send(self.turn, message)
    }

    /// The session is back: it has to be told what it was not.
    pub fn session_resumed(&mut self) -> Vec<Action> {
        match self.unsent.clone().filter(|_| self.flow.stage == Stage::Stopped) {
            Some(message) => self.send(self.turn, message),
            None => vec![],
        }
    }

    /// Whether the user talked to the session instead of deciding: if nothing
    /// changed by the end of the turn, they still have to.
    pub fn is_question(&self) -> bool {
        self.flow.stage == Stage::Continuing && self.interrupted == Some(Interrupted::Approval)
    }

    pub fn decide_checks(
        &mut self,
        revision: u64,
        how: ChecksDecision,
        config: &ProjectConfig,
    ) -> Result<Vec<Action>> {
        let waits = matches!(self.flow.stage, Stage::Stopped | Stage::AskChecks);
        ensure!(waits && self.flow.revision == revision, LATE);
        match how {
            ChecksDecision::Run => Ok(self.finished(config)),
            ChecksDecision::Skip => Ok(self.skip(None, config)),
            ChecksDecision::Agent => {
                ensure!(
                    self.flow.stage == Stage::AskChecks,
                    "it did not finish: run the checks, or skip them"
                );
                self.interrupted = Some(Interrupted::Decide);
                Ok(self.send(Stage::Continuing, Message::Decide))
            }
        }
    }

    /// Goes on without the checks. The user always sees it. `why` is what the
    /// session says, if it was not the user.
    fn skip(&mut self, why: Option<&str>, config: &ProjectConfig) -> Vec<Action> {
        self.stop_checks();
        let doubts = why.map_or_else(|| SKIPPED.into(), |why| format!("The agent skipped the checks: {why}"));
        self.draft(Some(doubts), config)
    }

    /// Runs the checks that could not run, and what goes after them. The round
    /// and the verdicts of the others stay, unless the files `changed` since:
    /// then nothing that was checked counts.
    pub fn check_again(
        &mut self,
        revision: u64,
        changed: bool,
        config: &ProjectConfig,
    ) -> Result<Vec<Action>> {
        self.check_approval(revision)?;
        ensure!(self.flow.can_check_again(), "all its checks could run: approve it, or send it back");
        if changed {
            return Ok(self.run_checks(config));
        }
        let failed = self.flow.checks.iter().filter(|check| check.state == CheckState::Error);
        self.group = failed.map(|check| check.group).min().unwrap_or_default();
        // What the ones before it left to the user is still there.
        let before = |check: &&Check| check.group < self.group;
        let before: Vec<_> = self.flow.checks.iter().filter(before).collect();
        self.doubts = if before.iter().any(|check| check.state == CheckState::Failed) {
            Some(UNRESOLVED.into())
        } else {
            unread(&before)
        };
        for check in self.flow.checks.iter_mut().filter(|check| check.state == CheckState::Error) {
            (check.state, check.summary) = (CheckState::Pending, None);
            check.findings.clear();
            check.unread.clear();
            check.denied.clear();
        }
        Ok(self.run_group(config))
    }

    /// Whether a review of this round gave its verdict.
    pub fn is_reviewed(&self) -> bool {
        let mut reviews = self.steps.iter().flatten().filter(|step| step.kind == StepKind::Review);
        let answered = |check: &Check| matches!(check.state, CheckState::Passed | CheckState::Failed);
        let checks = &self.flow.checks;
        reviews.any(|step| checks.iter().any(|check| check.name == step.name && answered(check)))
    }

    fn stop_checks(&mut self) {
        (self.ready, self.interrupted, self.unsent, self.talk) = (false, None, None, None);
        self.flow.checks.clear();
        self.failing.clear();
        self.steps.clear();
        self.group = 0;
    }

    /// From the first one.
    fn run_checks(&mut self, config: &ProjectConfig) -> Vec<Action> {
        self.stop_checks();
        self.steps = config.checks.clone();
        self.doubts = None;
        self.flow.max_rounds = config.max_rounds;
        for (group, steps) in self.steps.iter().enumerate() {
            self.flow.checks.extend(steps.iter().map(|step| Check {
                name: step.name.clone(),
                group,
                agent: None,
                state: CheckState::Pending,
                summary: None,
                findings: vec![],
                unread: vec![],
                denied: vec![],
            }));
        }
        let mut actions = self.run_group(config);
        if self.flow.stage == Stage::Checking {
            actions.push(Action::Compact);
        }
        actions
    }

    /// Runs the ones of the group that did not answer.
    fn run_group(&mut self, config: &ProjectConfig) -> Vec<Action> {
        let Some(steps) = self.steps.get(self.group) else {
            let doubts = self.doubts.take();
            return self.draft(doubts, config);
        };
        let mut steps = steps.clone();
        self.enter(Stage::Checking);
        steps.retain(|step| {
            let check = self.flow.checks.iter_mut().find(|check| check.name == step.name);
            check.is_some_and(|check| match check.state {
                CheckState::Pending | CheckState::Running => {
                    (check.state, check.agent) = (CheckState::Running, None);
                    true
                }
                _ => false,
            })
        });
        vec![Action::Check(steps)]
    }

    /// What came out of a check. Does nothing if it is not one that runs. The
    /// group is judged when all of it answered.
    pub fn checked(
        &mut self,
        name: &str,
        tests: bool,
        outcome: Outcome,
        config: &ProjectConfig,
    ) -> Vec<Action> {
        if self.flow.stage != Stage::Checking {
            return vec![];
        }
        let outcome = self.absorb(outcome, tests);
        let running = |check: &&mut Check| check.name == name && check.state == CheckState::Running;
        let Some(check) = self.flow.checks.iter_mut().find(running) else { return vec![] };
        if tests && outcome.state == CheckState::Failed && !outcome.approved {
            self.failing.push(name.to_owned());
        }
        // Whoever checked it does not agree with the author: it is a risk again.
        for note in outcome.findings.iter().filter(|note| note.kind == NoteKind::Risk) {
            let found = parts(&note.title);
            self.flow.dismissed.retain(|dismissed| !is_dismissed(&found, dismissed));
        }
        check.state = outcome.state;
        check.summary = outcome.summary;
        check.findings = outcome.findings;
        check.unread = outcome.unread;
        check.denied = outcome.denied;
        // What was found may be about something that the session changes now.
        if self.talk.is_some() { vec![] } else { self.judge_group(config) }
    }

    /// Goes on if all the checks of the group answered.
    fn judge_group(&mut self, config: &ProjectConfig) -> Vec<Action> {
        let group: Vec<_> = self.flow.checks.iter().filter(|check| check.group == self.group).collect();
        if group.iter().any(|check| check.state == CheckState::Running) {
            return vec![];
        }
        let errors: Vec<_> = group
            .iter()
            .filter(|check| check.state == CheckState::Error)
            .map(|check| format!("{}: {}", check.name, check.summary.as_deref().unwrap_or("it failed")))
            .collect();
        if !errors.is_empty() {
            return self.draft(Some(format!("A check could not run. {}", errors.join("; "))), config);
        }
        let unread = unread(&group);
        let failed: Vec<_> = group.into_iter().filter(|check| check.state == CheckState::Failed).collect();
        if !failed.is_empty() {
            if self.flow.round < self.flow.max_rounds {
                let checks = failed.iter().map(|check| check.name.clone()).collect();
                let findings =
                    failed.into_iter().map(|check| self.report(check)).collect::<Vec<_>>().join("\n\n");
                self.flow.round += 1;
                return self.send(Stage::Fixing, Message::Fix { checks, findings });
            }
            self.doubts = Some(UNRESOLVED.into());
        }
        self.doubts = self.doubts.take().or(unread);
        self.group += 1;
        self.run_group(config)
    }

    /// The agent that runs a check.
    pub fn set_agent(&mut self, name: &str, agent: &str) {
        let running = |check: &&mut Check| check.name == name && check.state == CheckState::Running;
        if let Some(check) = self.flow.checks.iter_mut().find(running) {
            check.agent = Some(agent.to_owned());
        }
    }

    fn draft(&mut self, doubts: Option<String>, config: &ProjectConfig) -> Vec<Action> {
        self.doubts = doubts;
        self.interrupted = None;
        self.flow.repos.clear();
        self.enter(Stage::Drafting);
        vec![Action::Draft { messages: config.commit }]
    }

    /// What would be committed is known. Goes on by itself only if there is
    /// nothing to look at. `problem` is why it is not known well.
    pub fn drafted(
        &mut self,
        repos: Vec<RepoChanges>,
        problem: Option<String>,
        config: &ProjectConfig,
    ) -> Vec<Action> {
        if self.flow.stage != Stage::Drafting {
            return vec![];
        }
        if self.doubts.is_none() {
            let any = |test: fn(&RepoChanges) -> bool| repos.iter().any(test);
            self.doubts = if problem.is_some() {
                problem
            } else if any(|repo| !repo.traces.is_empty()) {
                Some(TRACES.into())
            } else if !config.auto_approve {
                None
            } else if self.flow.task.is_none() && self.flow.plan.is_none() {
                Some(UNSEEN.into())
            } else if !self.flow.dismissed.is_empty() {
                Some(DISMISSED.into())
            } else if self.flow.checks.iter().any(|check| !check.denied.is_empty()) {
                Some(DENIED.into())
            } else if any(|repo| repo.files.iter().any(|file| file.before == Before::Partly)) {
                Some(MIXED.into())
            } else {
                None
            };
        }
        self.flow.repos = repos;
        self.enter(Stage::Approval);
        if self.doubts.is_none() && config.auto_approve {
            let commits = self.proposed();
            return self.approved(commits, config);
        }
        self.flow.reason = match &self.doubts {
            Some(doubts) if !self.settled.is_empty() => Some(format!(
                "{doubts} You answered {} risk(s) of this work before: they are not asked again.",
                self.settled.len()
            )),
            doubts => doubts.clone(),
        };
        vec![]
    }

    /// What is committed if the user does not choose: everything that is not
    /// from before the task.
    pub fn proposed(&self) -> Vec<RepoCommit> {
        let repos = self.flow.repos.iter().filter(|repo| repo.commit.is_none());
        let commits = repos.filter_map(|repo| {
            let (old, new): (Vec<_>, Vec<_>) = repo.files.iter().partition(|f| f.before == Before::Yes);
            (!new.is_empty() || repo.more_files > 0).then(|| RepoCommit {
                root: repo.root.clone(),
                message: repo.message.clone(),
                leave_out: old.iter().map(|file| file.path.clone()).collect(),
            })
        });
        commits.collect()
    }

    /// Whether the user can decide about what they saw.
    pub fn check_approval(&self, revision: u64) -> Result<()> {
        match self.flow.stage {
            Stage::Approval => ensure!(self.flow.revision == revision, LATE),
            Stage::Committing | Stage::Clearing => bail!("it was already approved"),
            _ => bail!("there is nothing to approve yet"),
        }
        Ok(())
    }

    pub fn approve(
        &mut self,
        revision: u64,
        commits: Vec<RepoCommit>,
        config: &ProjectConfig,
    ) -> Result<Vec<Action>> {
        self.check_approval(revision)?;
        self.settle("approved");
        Ok(self.approved(commits, config))
    }

    fn approved(&mut self, commits: Vec<RepoCommit>, config: &ProjectConfig) -> Vec<Action> {
        self.doubts = None;
        if config.commit && !commits.is_empty() {
            self.enter(Stage::Committing);
            return vec![Action::Commit(commits)];
        }
        self.clear(config)
    }

    pub fn reject(&mut self, revision: u64, feedback: &str) -> Result<Vec<Action>> {
        self.check_approval(revision)?;
        self.flow.round = 0;
        self.doubts = None;
        Ok(self.send(Stage::Fixing, Message::Reject(feedback.trim().to_owned())))
    }

    /// Everything was committed.
    pub fn committed(&mut self, config: &ProjectConfig) -> Vec<Action> {
        if self.flow.stage != Stage::Committing { vec![] } else { self.clear(config) }
    }

    /// The user decides again, about what is left.
    pub fn back_to_approval(&mut self, repos: Vec<RepoChanges>, reason: String) {
        if matches!(self.flow.stage, Stage::Committing | Stage::Approval) {
            self.enter(Stage::Approval);
            self.flow.repos = repos;
            self.flow.reason = Some(reason.clone());
            self.doubts = Some(reason);
        }
    }

    fn clear(&mut self, config: &ProjectConfig) -> Vec<Action> {
        if config.clear {
            self.enter(Stage::Clearing);
            return vec![Action::Clear];
        }
        Self::next(config)
    }

    /// The session has a new conversation.
    pub fn cleared(&mut self, config: &ProjectConfig) -> Vec<Action> {
        if self.flow.stage != Stage::Clearing { vec![] } else { Self::next(config) }
    }

    fn next(config: &ProjectConfig) -> Vec<Action> {
        vec![if config.next { Action::Next } else { Action::Done }]
    }

    /// Goes on after the core stopped, wherever it was. The session was
    /// resumed, in a turn that nobody finished.
    pub fn resume(&mut self, commits: Vec<RepoCommit>, config: &ProjectConfig) -> Vec<Action> {
        match self.flow.stage {
            Stage::Working | Stage::Fixing | Stage::Continuing => match self.unsent.clone() {
                Some(message) => vec![Action::Send(message)],
                None if self.ready => self.turn_ended(true, config),
                None => {
                    self.unsent = Some(Message::Continue);
                    vec![Action::Send(Message::Continue)]
                }
            },
            Stage::Stopped | Stage::AskChecks | Stage::Approval => vec![],
            Stage::Checking if self.talk.as_ref().is_some_and(|talk| talk.edited) => self.talk_ended(config),
            Stage::Checking => {
                self.talk = None;
                let running = |check: &Check| check.group == self.group && check.state == CheckState::Running;
                match self.flow.checks.iter().any(running) {
                    true => self.run_group(config),
                    // They answered while the session talked with the user.
                    false => self.judge_group(config),
                }
            }
            Stage::Drafting => vec![Action::Draft { messages: config.commit }],
            Stage::Committing => vec![Action::Commit(commits)],
            Stage::Clearing => vec![Action::Clear],
        }
    }
}

/// What to tell the user about the first check that did not look at everything.
fn unread(checks: &[&Check]) -> Option<String> {
    let check = checks.iter().find(|check| !check.unread.is_empty())?;
    let (name, n) = (&check.name, check.unread.len());
    let files = if n == 1 { "one of the files" } else { &format!("{n} of the files") };
    Some(format!("The check \"{name}\" did not look at {files} that changed."))
}

fn some(text: &str) -> Option<String> {
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

/// `/compact` and the like: they are not work.
fn is_command(prompt: &str) -> bool {
    let command = prompt.split_whitespace().next().unwrap_or_default();
    matches!(command, "/compact" | "/clear")
}

impl Machine {
    /// Whether a note is a risk that the user answered already.
    fn is_settled(&self, note: &Note) -> bool {
        let found = parts(&note.title);
        self.settled.iter().any(|settled| found.are(&settled.id, &settled.place, &settled.text))
    }

    /// The user answered the risks that the failed checks found.
    fn settle(&mut self, answer: &str) {
        let answer = answer.trim();
        let new: Vec<Settled> = self
            .flow
            .checks
            .iter()
            .filter(|check| check.state == CheckState::Failed)
            .flat_map(|check| check.findings.iter())
            .filter(|note| note.kind == NoteKind::Risk && !self.is_settled(note))
            .map(|note| {
                let found = parts(&note.title);
                let id = id_of(&found.place, &found.text);
                Settled {
                    id,
                    place: found.place,
                    text: found.text,
                    title: note.title.clone(),
                    answer: answer.to_owned(),
                }
            })
            .collect();
        for settled in new {
            if !self.settled.iter().any(|known| known.id == settled.id) {
                self.settled.push(settled);
            }
        }
    }

    /// A check that found only the risks that were answered is not a failure.
    /// If a tests check says fail, a test failed: that is not a judgment that
    /// the user accepted. It passes only if its own verdict was ok.
    fn absorb(&self, mut outcome: Outcome, tests: bool) -> Outcome {
        if outcome.state != CheckState::Failed || (tests && !outcome.approved) {
            return outcome;
        }
        let risks: Vec<_> = outcome.findings.iter().filter(|note| note.kind == NoteKind::Risk).collect();
        if !risks.is_empty() && risks.iter().all(|note| self.is_settled(note)) {
            outcome.state = CheckState::Passed;
            // A verdict of ok says more, such as how many tests pass.
            if !outcome.approved {
                outcome.summary = Some("The risks it found were already answered by the user.".into());
            }
        }
        outcome
    }

    /// The risks of the failed checks that the user did not answer yet, and
    /// that whoever does the work did not dismiss.
    pub fn open_risks(&self) -> Vec<Settled> {
        if self.flow.stage != Stage::Fixing {
            return vec![];
        }
        self.flow
            .checks
            .iter()
            .filter(|check| check.state == CheckState::Failed)
            .flat_map(|check| check.findings.iter())
            .filter(|note| note.kind == NoteKind::Risk && !self.is_settled(note))
            .map(|note| {
                let found = parts(&note.title);
                Settled {
                    id: risk_id(note),
                    place: found.place,
                    text: found.text,
                    title: note.title.clone(),
                    answer: String::new(),
                }
            })
            .filter(|risk| !self.flow.dismissed.iter().any(|dismissed| dismissed.id == risk.id))
            .collect()
    }

    /// Whoever does the work says that an open risk is not real. The next checks
    /// are told, and the user sees it. Nothing is settled.
    pub fn dismiss(&mut self, id: &str, reason: &str) -> Result<()> {
        let reason = reason.trim();
        ensure!(!reason.is_empty(), "say why {id} is not a risk");
        let open = self.open_risks();
        let risk = open.into_iter().find(|risk| risk.id.eq_ignore_ascii_case(id));
        let Some(risk) = risk else { bail!("{id} is not an open risk of this work") };
        let of_failing =
            self.flow.checks.iter().filter(|check| self.failing.contains(&check.name)).any(|check| {
                check.findings.iter().any(|note| note.kind == NoteKind::Risk && risk_id(note) == risk.id)
            });
        ensure!(!of_failing, "{id} is of a test that fails: correct the code, or the test if it is wrong");
        // Without the id that it had in other words: its own one goes next to it.
        let title: Vec<_> = risk.title.split_whitespace().filter(|word| !is_id(word)).collect();
        self.flow.dismissed.push(Dismissed {
            id: risk.id,
            title: title.join(" "),
            reason: reason.to_owned(),
        });
        Ok(())
    }

    /// What the reviewers are told: the risks that the author dismissed, and why.
    pub fn dismissed_brief(&self) -> String {
        let lines = self.flow.dismissed.iter().map(|risk| {
            let reason = risk.reason.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("- {}: {} (the author says: {reason})", risk.id, risk.title)
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Records that a question asks the user to accept these open risks.
    /// Their ids are checked by the caller. Returns the risks it recorded.
    pub fn ask_risks(&mut self, question: QuestionId, option: usize, ids: &[String]) -> Result<Vec<String>> {
        let open = self.open_risks();
        let mut risks = vec![];
        for id in ids {
            let Some(risk) = open.iter().find(|risk| risk.id.eq_ignore_ascii_case(id)) else {
                bail!("{id} is not an open risk of this work")
            };
            risks.push(risk.clone());
        }
        let titles = risks.iter().map(|risk| risk.title.clone()).collect();
        self.asked.retain(|asked| asked.question != question);
        self.asked.push(Asked { question, option, risks });
        Ok(titles)
    }

    /// The option that accepts the risks of a question, if it is one of them.
    pub fn asked_option(&self, question: QuestionId) -> Option<usize> {
        self.asked.iter().find(|asked| asked.question == question).map(|asked| asked.option)
    }

    /// A question that the user answered: if it accepted the risks, they are
    /// settled with that answer. Returns whether the flow changed.
    pub fn answered(&mut self, question: QuestionId, selected: &[usize], answer: &str) -> bool {
        let Some(at) = self.asked.iter().position(|asked| asked.question == question) else { return false };
        let asked = self.asked.remove(at);
        if !selected.contains(&asked.option) {
            return false;
        }
        for mut risk in asked.risks {
            if self.is_settled_id(&risk.id) {
                continue;
            }
            // Now it is the user who says so.
            self.flow.dismissed.retain(|dismissed| dismissed.id != risk.id);
            risk.answer = answer.trim().to_owned();
            self.settled.push(risk);
        }
        true
    }

    fn is_settled_id(&self, id: &str) -> bool {
        self.settled.iter().any(|settled| settled.id.eq_ignore_ascii_case(id))
    }

    /// What the reviewers are told: the risks that the user answered, to refer
    /// to them by id.
    pub fn settled_brief(&self) -> String {
        let lines = self.settled.iter().map(|settled| {
            format!("- {}: {} (the user answered: {})", settled.id, settled.title, settled.answer)
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// The risks that the user answered, by the plan or the flow before.
    pub fn settled(&self) -> &[Settled] {
        &self.settled
    }

    /// What a check found, for the session: the worst first, except for the
    /// risks that were answered.
    fn report(&self, check: &Check) -> String {
        let mut lines = vec![format!("## {}", check.name)];
        if let Some(summary) = &check.summary {
            lines.push(summary.clone());
        }
        let mut findings: Vec<_> = check.findings.iter().filter(|note| !self.is_settled(note)).collect();
        findings.sort_by_key(|note| note.kind != NoteKind::Risk);
        for note in findings {
            let kind = match note.kind {
                NoteKind::Risk => "RISK",
                NoteKind::Nit => "NIT",
                _ => "INFO",
            };
            match note.kind {
                NoteKind::Risk => lines.push(format!("- {kind} {} {}", risk_id(note), note.title)),
                _ => lines.push(format!("- {kind} {}", note.title)),
            }
            lines.extend(note.body.lines().map(|line| format!("  {line}").trim_end().to_owned()));
        }
        lines.join("\n")
    }
}

/// Whether a note is a risk that was dismissed.
fn is_dismissed(found: &Parts, dismissed: &Dismissed) -> bool {
    let of = parts(&dismissed.title);
    found.are(&dismissed.id, &of.place, &of.text)
}

/// The outcome of a check, by how its agent ended and the notes that it left.
/// None if it has to run again.
pub fn judge(status: &AgentStatus, notes: Vec<Note>) -> Option<Outcome> {
    let error = |summary: &str| Some(Outcome::error(summary.to_owned()));
    match status {
        AgentStatus::Done => {}
        AgentStatus::Interrupted => return None,
        AgentStatus::Running | AgentStatus::Stalled { .. } => return error("it has not finished"),
        AgentStatus::Failed { error: reason } => return error(reason),
        AgentStatus::Stopped => return error("it was stopped"),
    }
    let is_verdict = |note: &Note| matches!(note.kind, NoteKind::ResultOk | NoteKind::ResultFail);
    let (verdicts, findings): (Vec<_>, Vec<_>) = notes.into_iter().partition(is_verdict);
    let verdict = verdicts.into_iter().next_back();
    let approved = verdict.as_ref().is_some_and(|note| note.kind == NoteKind::ResultOk);
    let risky = findings.iter().any(|note| note.kind == NoteKind::Risk);
    let state = match &verdict {
        // Whatever it says of all of it.
        _ if risky => CheckState::Failed,
        Some(_) if approved => CheckState::Passed,
        Some(_) => CheckState::Failed,
        None => CheckState::Error,
    };
    let summary = verdict.map(|note| note.title).or_else(|| {
        // Silence is not an approval.
        (state == CheckState::Error).then(|| "it ended without saying `bcode result`".to_owned())
    });
    Some(Outcome { state, approved, summary, findings, ..Outcome::default() })
}

/// Whether to compact a session that uses this percentage of its context.
pub fn wants_compaction(above: Option<u8>, used: Option<f32>) -> bool {
    above.is_some_and(|above| above == 0 || used.is_some_and(|used| used > f32::from(above)))
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;
