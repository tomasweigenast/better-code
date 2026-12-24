//! What the core answers about memory and costs, for the tests and for the
//! demo: the same answers, from data like a few weeks of real work.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use bc_domain::memory::Similar;
use bc_proto::{
    CheckCounts, Found, Memory, MemoryAction, MemoryDraft, MemoryEdit, MemoryId, MemoryKind, MemoryRevision,
    MemorySource, Millis, PlanRef, ProjectId, ProjectMemory, Proposal, Proposed, Provenance, Reply,
    SearchMethod, Secret, TelegramAction, TelegramPairing, TelegramState, TelegramStatus, Tokens, Usage,
    UsageBy, UsageFilter, UsageReport, UsageRow, Usd, now,
};

const DAY: Millis = 86_400_000;

/// The memories and the proposals of every project, with their history.
#[derive(Default)]
pub struct MemoryStore {
    project: ProjectId,
    memories: Vec<Memory>,
    proposals: Vec<Proposal>,
    history: BTreeMap<MemoryId, Vec<MemoryRevision>>,
    next: i64,
    revision: u64,
}

fn by(author: &str, source: MemorySource, plan: Option<&str>) -> Provenance {
    Provenance {
        author: author.into(),
        source,
        session: None,
        agent: None,
        plan: plan.map(|plan| PlanRef { plan: plan.into(), stage: None }),
    }
}

fn draft(kind: MemoryKind, title: &str, content: &str, topic: Option<&str>) -> MemoryDraft {
    MemoryDraft {
        kind,
        title: title.into(),
        content: content.into(),
        topic: topic.map(str::to_owned),
        folder: None,
        keywords: String::new(),
    }
}

impl MemoryStore {
    /// Nothing is remembered yet.
    pub fn empty(project: ProjectId) -> Self {
        Self { project, next: 1, ..Self::default() }
    }

    /// What `storefront` remembers, with the proposals that wait and some history.
    pub fn sample(project: ProjectId, now: Millis) -> Self {
        let mut store = Self::empty(project);
        let add = |store: &mut Self, draft: MemoryDraft, by: Provenance, pinned: bool, ago: Millis| {
            let id = store.next;
            store.next += 1;
            let at = now - ago * 60_000;
            let memory = Memory {
                id,
                project,
                draft: draft.clone(),
                pinned,
                by: by.clone(),
                created_at: at,
                updated_at: at,
                revision: 1,
                trust: Default::default(),
            };
            store.history.insert(
                id,
                vec![MemoryRevision { replaced: None, revision: 1, draft, author: by.author, at }],
            );
            store.memories.push(memory);
        };
        let mut decision = draft(
            MemoryKind::Decision,
            "We run Postgres 16 in production",
            "We chose Postgres 16 for its generated columns and better partitioning. MySQL is not used \
             for anything new; what is still in MySQL moves when someone touches it.",
            Some("db/engine"),
        );
        decision.folder = Some(10);
        decision.keywords = "database engine sql base de datos motor".into();
        add(&mut store, decision, by("you", MemorySource::User, None), true, 60 * 24 * 12);
        add(
            &mut store,
            draft(
                MemoryKind::Convention,
                "Migrations are forward-only",
                "Never edit a migration that has shipped. Add a new file with the next number. The \
                 rollback is a new migration too.",
                Some("db/migrations"),
            ),
            by("you", MemorySource::User, None),
            false,
            60 * 24 * 9,
        );
        add(
            &mut store,
            draft(
                MemoryKind::Gotcha,
                "Tests need TZ=UTC",
                "The snapshot tests break when the machine is not on UTC. `make test` sets it; plain \
                 `cargo test` does not.",
                None,
            ),
            by("review (codex)", MemorySource::Proposal, Some("shop-redesign")),
            false,
            60 * 24 * 4,
        );
        add(
            &mut store,
            draft(
                MemoryKind::Gotcha,
                "The payments webhook retries three times",
                "If we respond slowly, the provider resends the event up to three times. Payment routes \
                 must be idempotent: the order key prevents charging twice.",
                Some("payments/webhooks"),
            ),
            by("session k3f9", MemorySource::Extraction, None),
            false,
            60 * 6,
        );
        add(
            &mut store,
            draft(
                MemoryKind::Fact,
                "Feature flags live in the flags table",
                "Not in environment variables. A flag is read per request and cached for 30 seconds.",
                Some("flags"),
            ),
            by("you", MemorySource::User, None),
            false,
            60 * 24 * 20,
        );
        add(
            &mut store,
            draft(
                MemoryKind::Fact,
                "The nightly job runs at 03:00 UTC",
                "It recalculates the totals of the previous day's orders. If it fails, it does not retry: it has to be \
                 started again by hand from the operations panel.",
                None,
            ),
            by("scan", MemorySource::Scan, None),
            false,
            60 * 24 * 2,
        );
        add(
            &mut store,
            draft(
                MemoryKind::Convention,
                "Commit messages are in English",
                "Conventional Commits, with the scope of the folder that changed.",
                None,
            ),
            by("you", MemorySource::User, None),
            false,
            60 * 24 * 30,
        );
        let long = "The checkout calls three services in a row: pricing, tax and stock. Pricing is the only \
                    one that is allowed to fail the whole request. Tax failures fall back to the last known \
                    rate for the country and log a warning, and stock failures are retried in the background \
                    because a stale count is better than an empty cart. Do not change this order without \
                    talking to the people who run the pricing service, they have their own timeouts.";
        add(
            &mut store,
            draft(MemoryKind::Decision, "Order of the checkout calls", long, Some("checkout/order")),
            by("review (codex)", MemorySource::Proposal, Some("shop-redesign")),
            false,
            60 * 24 * 6,
        );
        for (kind, title, content, author, source, ago) in [
            (
                MemoryKind::Fact,
                "The staging API listens on port 8081",
                "Local runs use 8080; the compose file maps staging to 8081.",
                "scan",
                MemorySource::Scan,
                30,
            ),
            (
                MemoryKind::Convention,
                "Route names use kebab-case",
                "For example `/orders/in-progress`, never `/ordersInProgress`.",
                "review (codex)",
                MemorySource::Proposal,
                90,
            ),
            (
                MemoryKind::Gotcha,
                "Redis TTL is in seconds, not milliseconds",
                "`SET key v PX` takes milliseconds: a TTL of 60 written as `EX` is a minute, as `PX` it is 60 ms.",
                "session a1b2",
                MemorySource::Extraction,
                12,
            ),
            (
                MemoryKind::Decision,
                "GraphQL was dropped for the internal panel",
                "Too much for a four-screen panel. REST stays, with a typed client.",
                "plan shop-redesign",
                MemorySource::Proposal,
                240,
            ),
            (
                MemoryKind::Fact,
                "The nightly job runs at 04:30 UTC",
                "It was moved so that the backup ends first. It still recalculates the totals of the previous day, \
                 and retries twice if it fails.",
                "session k3f9",
                MemorySource::Extraction,
                300,
            ),
        ] {
            let id = store.next;
            store.next += 1;
            store.proposals.push(Proposal {
                id,
                project,
                draft: draft(kind, title, content, None),
                by: by(author, source, None),
                at: now - ago * 60_000,
                similar: vec![],
            });
        }
        for memory in &mut store.memories {
            let days = (now - memory.updated_at) / DAY;
            memory.trust.unused = days >= 30;
            if !memory.trust.unused {
                memory.trust.shown = usize::try_from(days).unwrap_or_default() * 2 + 1;
                memory.trust.last_shown = Some(now - 3 * 3_600_000);
            }
            if memory.draft.topic.as_deref() == Some("flags") {
                memory.trust.changed_files =
                    vec!["api/src/flags.rs".into(), "api/migrations/0031_flags.sql".into()];
            }
        }
        store.revision = 1;
        store
    }

    /// What the project remembers, as the snapshot has it.
    pub fn summary(&self) -> ProjectMemory {
        ProjectMemory {
            project: self.project,
            memories: self.memories.len(),
            pending: self.proposals.len(),
            revision: self.revision,
        }
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    fn find(&mut self, id: MemoryId) -> Result<&mut Memory> {
        match self.memories.iter_mut().find(|m| m.id == id) {
            Some(memory) => Ok(memory),
            None => bail!("There is no memory m{id}"),
        }
    }

    fn sorted(&self) -> Vec<Memory> {
        let mut memories = self.memories.clone();
        crate::model::memory::sort(&mut memories);
        memories
    }

    fn record(&mut self, id: MemoryId, author: &str, at: Millis) {
        if let Some(memory) = self.memories.iter().find(|m| m.id == id).cloned() {
            let versions = self.history.entry(id).or_default();
            versions.push(MemoryRevision {
                replaced: None,
                revision: memory.revision,
                draft: memory.draft,
                author: author.into(),
                at,
            });
        }
    }

    /// Changes what a draft says, with what the edit names.
    fn apply(draft: &mut MemoryDraft, edit: &MemoryEdit) {
        if let Some(kind) = edit.kind {
            draft.kind = kind;
        }
        if let Some(title) = &edit.title {
            draft.title = title.clone();
        }
        if let Some(content) = &edit.content {
            draft.content = content.clone();
        }
        if let Some(topic) = &edit.topic {
            draft.topic = (!topic.is_empty()).then(|| topic.clone());
        }
        if let Some(folder) = edit.folder {
            draft.folder = (folder != 0).then_some(folder);
        }
        if let Some(keywords) = &edit.keywords {
            draft.keywords = keywords.clone();
        }
    }

    /// Answers a request of the memory of the project, as the core does.
    pub fn handle(&mut self, action: MemoryAction, now: Millis) -> Result<Reply> {
        Ok(match action {
            MemoryAction::Search { query, kind, limit, text_only } => {
                let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
                if words.is_empty() {
                    let mut memories = self.sorted();
                    memories.truncate(limit.unwrap_or(5));
                    return Ok(Reply::Found(Found { memories, method: SearchMethod::Recent, note: None }));
                }
                let mut memories: Vec<Memory> = self
                    .sorted()
                    .into_iter()
                    .filter(|m| kind.is_none_or(|kind| m.draft.kind == kind))
                    .filter(|m| {
                        let text = format!(
                            "{} {} {}",
                            m.draft.title,
                            m.draft.content,
                            m.draft.topic.clone().unwrap_or_default()
                        )
                        .to_lowercase();
                        words.iter().any(|word| text.contains(word.as_str()))
                    })
                    .collect();
                memories.truncate(limit.unwrap_or(5));
                let method = match (text_only, memories.is_empty()) {
                    (false, false) => SearchMethod::Model,
                    _ => SearchMethod::Text,
                };
                // A model that is not there says so, next to the words' answer.
                let note = (!text_only)
                    .then(|| "The model did not answer in time. These are the words' matches.".to_owned());
                Reply::Found(Found { memories, method, note })
            }
            MemoryAction::List { kind } => Reply::Memories(
                self.sorted().into_iter().filter(|m| kind.is_none_or(|k| m.draft.kind == k)).collect(),
            ),
            MemoryAction::Get { memory } => Reply::Memory(Box::new(self.find(memory)?.clone())),
            MemoryAction::Add { draft, pinned } => {
                if draft.title.trim().is_empty() {
                    bail!("The title is empty");
                }
                // A memory with the same topic takes the place of the one there is.
                let same = draft.topic.as_ref().and_then(|topic| {
                    self.memories.iter().find(|m| m.draft.topic.as_ref() == Some(topic)).map(|m| m.id)
                });
                let id = match same {
                    Some(id) => {
                        self.record(id, "you", now);
                        let memory = self.find(id)?;
                        memory.draft = draft;
                        memory.updated_at = now;
                        memory.revision += 1;
                        id
                    }
                    None => {
                        let id = self.next;
                        self.next += 1;
                        self.memories.push(Memory {
                            id,
                            project: self.project,
                            draft: draft.clone(),
                            pinned,
                            by: by("you", MemorySource::User, None),
                            created_at: now,
                            updated_at: now,
                            revision: 1,
                            trust: Default::default(),
                        });
                        self.history.insert(
                            id,
                            vec![MemoryRevision {
                                replaced: None,
                                revision: 1,
                                draft,
                                author: "you".into(),
                                at: now,
                            }],
                        );
                        id
                    }
                };
                self.changed();
                Reply::Memory(Box::new(self.find(id)?.clone()))
            }
            MemoryAction::Edit { memory, edit } => {
                if edit.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
                    bail!("The title is empty");
                }
                self.record(memory, "you", now);
                let target = self.find(memory)?;
                Self::apply(&mut target.draft, &edit);
                target.updated_at = now;
                target.revision += 1;
                let copy = target.clone();
                self.changed();
                Reply::Memory(Box::new(copy))
            }
            MemoryAction::Pin { memory, pinned } => {
                let target = self.find(memory)?;
                target.pinned = pinned;
                let copy = target.clone();
                self.changed();
                Reply::Memory(Box::new(copy))
            }
            MemoryAction::Confirm { memory } => {
                let target = self.find(memory)?;
                target.trust.changed_files.clear();
                let copy = target.clone();
                self.changed();
                Reply::Memory(Box::new(copy))
            }
            MemoryAction::Remove { memory } => {
                self.find(memory)?;
                self.memories.retain(|m| m.id != memory);
                self.changed();
                Reply::Ok
            }
            MemoryAction::History { memory } => {
                self.find(memory)?;
                Reply::Revisions(self.history.get(&memory).cloned().unwrap_or_default())
            }
            MemoryAction::Propose { draft } => {
                let id = self.next;
                self.next += 1;
                let proposal = Proposal {
                    id,
                    project: self.project,
                    draft,
                    by: by("you", MemorySource::Proposal, None),
                    at: now,
                    similar: vec![],
                };
                self.proposals.push(proposal.clone());
                self.changed();
                Reply::Proposed(Proposed::New(Box::new(proposal)))
            }
            MemoryAction::Pending => {
                let mut proposals = self.proposals.clone();
                proposals.sort_by_key(|p| p.at);
                let similar = Similar::new(&self.memories);
                for proposal in &mut proposals {
                    proposal.similar = similar.to(&proposal.draft).into_iter().cloned().collect();
                }
                Reply::Proposals(proposals)
            }
            MemoryAction::EditProposal { proposal, edit } => {
                let Some(target) = self.proposals.iter_mut().find(|p| p.id == proposal) else {
                    bail!("There is no proposal p{proposal}")
                };
                Self::apply(&mut target.draft, &edit);
                let copy = target.clone();
                self.changed();
                Reply::Proposals(vec![copy])
            }
            MemoryAction::Approve { proposals, replace } => {
                let take = |p: &Proposal| proposals.is_empty() || proposals.contains(&p.id);
                let (taken, kept): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut self.proposals).into_iter().partition(take);
                self.proposals = kept;
                for proposal in taken {
                    let id = self.next;
                    self.next += 1;
                    self.memories.push(Memory {
                        id,
                        project: self.project,
                        draft: proposal.draft.clone(),
                        pinned: false,
                        by: proposal.by,
                        created_at: now,
                        updated_at: now,
                        revision: 1,
                        trust: Default::default(),
                    });
                    self.history.insert(
                        id,
                        vec![MemoryRevision {
                            replaced: None,
                            revision: 1,
                            draft: proposal.draft,
                            author: "you".into(),
                            at: now,
                        }],
                    );
                }
                if let Some(old) = replace {
                    self.memories.retain(|memory| memory.id != old);
                }
                self.changed();
                Reply::Memories(self.sorted())
            }
            MemoryAction::Reject { proposals, reason: _ } => {
                self.proposals.retain(|p| !(proposals.is_empty() || proposals.contains(&p.id)));
                self.changed();
                Reply::Ok
            }
            MemoryAction::Context { .. } => Reply::Text(String::new()),
            MemoryAction::Log { .. } => Reply::MemoryLog(vec![]),
            MemoryAction::Scan { .. } => bail!("The scan is not in this demo"),
            MemoryAction::SuggestKeywords { .. } | MemoryAction::FillKeywords { .. } => {
                bail!("The keywords are written with the command")
            }
        })
    }
}

/// One run of an agent or a session, as the core keeps what it cost.
pub struct Run {
    pub at: Millis,
    pub project: ProjectId,
    pub plan: Option<(String, String)>,
    pub task: Option<(i64, String)>,
    pub session: String,
    pub role: String,
    pub model: String,
    pub usage: Usage,
}

/// The work of the last weeks, by run.
#[derive(Default)]
pub struct Ledger {
    pub runs: Vec<Run>,
    pub projects: Vec<(ProjectId, String)>,
}

/// A small generator that does not need a crate: the same data every time.
fn lcg(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    *seed >> 33
}

impl Ledger {
    /// Two weeks of work in two projects: several plans, tasks, roles and
    /// models, and runs that nobody reported a cost for.
    pub fn sample(now: Millis) -> Self {
        let mut seed = 0x5eed_u64;
        let roles = ["implement", "review", "memory", "checks", "docs"];
        let models = ["opus", "sonnet", "haiku"];
        let mut runs = vec![];
        for days_ago in 0..14 {
            let day = now - days_ago * DAY;
            let count = 3 + lcg(&mut seed) % 6;
            for n in 0..count {
                let r = lcg(&mut seed);
                let project = if r.is_multiple_of(3) { 2 } else { 1 };
                let at = day - (lcg(&mut seed) % 20) as i64 * 3_600_000 - n as i64 * 60_000;
                let (plan, task) = if project == 1 && r.is_multiple_of(2) {
                    (
                        Some(("shop-redesign".to_owned(), "Shop redesign".to_owned())),
                        Some((n as i64 + 1, "Move the totals to the server".to_owned())),
                    )
                } else if project == 1 {
                    (None, Some((100 + n as i64, "Paginate the orders".to_owned())))
                } else {
                    (None, None)
                };
                let silent = lcg(&mut seed).is_multiple_of(9);
                let cost = (!silent).then(|| Usd(((lcg(&mut seed) % 900) as i64 + 20) * 1_000_000));
                let tokens = Tokens {
                    input: lcg(&mut seed) % 90_000,
                    output: lcg(&mut seed) % 12_000,
                    cache_read: lcg(&mut seed) % 900_000,
                    cache_write: lcg(&mut seed) % 40_000,
                };
                runs.push(Run {
                    at,
                    project,
                    plan,
                    task,
                    session: format!("s{}", r % 4),
                    role: roles[(lcg(&mut seed) % roles.len() as u64) as usize].into(),
                    model: models[(lcg(&mut seed) % models.len() as u64) as usize].into(),
                    usage: Usage { cost, tokens: Some(tokens), unknown: u32::from(silent) },
                });
            }
        }
        // The days of the first week were not reported at all: that is data.
        runs.retain(|run| !(run.at < now - 9 * DAY && run.project == 2));
        Self { runs, projects: vec![(1, "storefront".into()), (2, "better-code".into())] }
    }

    fn project_name(&self, id: ProjectId) -> String {
        self.projects.iter().find(|(p, _)| *p == id).map_or_else(|| "a project".into(), |(_, n)| n.clone())
    }

    /// What the runs that pass the filter cost, in rows of `by`.
    pub fn report(&self, filter: &UsageFilter, by: UsageBy, now: Millis) -> UsageReport {
        let runs: Vec<&Run> = self
            .runs
            .iter()
            .filter(|run| filter.project.is_none_or(|p| run.project == p))
            .filter(|run| {
                filter.plan.as_ref().is_none_or(|p| run.plan.as_ref().is_some_and(|(id, _)| id == p))
            })
            .filter(|run| filter.since.is_none_or(|since| run.at >= since))
            .filter(|run| filter.until.is_none_or(|until| run.at < until))
            .filter(|run| run.at <= now)
            .collect();
        let mut groups: BTreeMap<(Option<String>, String), Usage> = BTreeMap::new();
        for run in &runs {
            let (key, label) = match by {
                UsageBy::Day => (Some(day_key(run.at)), day_key(run.at)),
                UsageBy::Project => (Some(run.project.to_string()), self.project_name(run.project)),
                UsageBy::Plan => match &run.plan {
                    Some((id, name)) => (Some(id.clone()), name.clone()),
                    None => (None, "Without a plan".into()),
                },
                UsageBy::Task => match &run.task {
                    Some((id, text)) => (Some(id.to_string()), text.clone()),
                    None => (None, "Without a task".into()),
                },
                UsageBy::Session => (Some(run.session.clone()), format!("Session {}", run.session)),
                UsageBy::Role | UsageBy::Stage => (Some(run.role.clone()), run.role.clone()),
                UsageBy::Agent => (
                    Some(format!("{}-{}", run.role, run.session)),
                    format!("{} in {}", run.role, run.session),
                ),
                UsageBy::Model => (Some(run.model.clone()), run.model.clone()),
                UsageBy::Version if run.at < now - 9 * DAY => (None, "Before versions were recorded".into()),
                UsageBy::Version => (Some("1.0.0".into()), "1.0.0".into()),
            };
            let usage = Usage { cost: run.usage.cost, tokens: run.usage.tokens, unknown: run.usage.unknown };
            let entry = groups.entry((key, label)).or_default();
            *entry = *entry + usage;
        }
        let mut rows: Vec<UsageRow> = groups
            .into_iter()
            .map(|((key, label), usage)| {
                let checks = match (by, key.as_deref()) {
                    (UsageBy::Role, Some("review")) | (UsageBy::Version, Some(_)) => {
                        Some(CheckCounts { runs: 14, failed: 5, tasks: 9, rounds: 4, unread: 2, denied: 1 })
                    }
                    _ => None,
                };
                UsageRow { key, label, usage, checks }
            })
            .collect();
        match by {
            UsageBy::Day => rows.sort_by(|a, b| b.key.cmp(&a.key)),
            _ => rows.sort_by(|a, b| b.usage.cost.cmp(&a.usage.cost).then(a.label.cmp(&b.label))),
        }
        let total = rows.iter().map(|row| row.usage).sum();
        UsageReport { rows, total }
    }
}

/// The day of a moment in UTC as `2026-12-23`.
fn day_key(at: Millis) -> String {
    // Civil from days, after Howard Hinnant's algorithm.
    let z = at.div_euclid(DAY) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The settings that are kept by the core: prompts, presets and backends. The
/// same answers as the core gives, for the tests and the demo.
pub struct ConfigStore {
    pub prompts: Vec<bc_proto::PromptInfo>,
    pub backends: Vec<bc_proto::BackendInfo>,
    pub presets: Vec<bc_proto::Preset>,
}

impl Default for ConfigStore {
    /// The two backends that are always there, and nothing else.
    fn default() -> Self {
        let built_in = |name: &str, models: &[&str]| bc_proto::BackendInfo {
            name: name.into(),
            models: models.iter().map(|m| (*m).to_owned()).collect(),
            default_model: None,
            efforts: vec![],
            default_effort: None,
            spec: None,
        };
        Self {
            prompts: vec![],
            backends: vec![built_in("claude", &["opus"]), built_in("codex", &[])],
            presets: vec![],
        }
    }
}

impl ConfigStore {
    /// The answer to the requests about them, or `None` for the others.
    pub fn handle(&mut self, request: &bc_proto::Request) -> Option<Result<bc_proto::Reply>> {
        use bc_proto::{Reply, Request};
        Some(match request {
            Request::Prompts => Ok(Reply::Prompts(self.prompts.clone())),
            Request::Presets => Ok(Reply::Presets(self.presets.clone())),
            Request::Backends => Ok(Reply::Backends(self.backends.clone())),
            Request::SetPrompt { key, text, .. } => self.set_prompt(key, text.as_deref()).map(|()| Reply::Ok),
            Request::SetBackend { name, spec } => self.set_backend(name, spec.as_ref()).map(|()| Reply::Ok),
            _ => return None,
        })
    }

    fn set_prompt(&mut self, key: &str, text: Option<&str>) -> Result<()> {
        let Some(prompt) = self.prompts.iter_mut().find(|p| p.key == key) else {
            bail!("There is no prompt {key}");
        };
        if let Some(text) = text {
            // A name that the prompt does not have would be left as it is: refused.
            for used in placeholders(text) {
                if !prompt.variables.contains(&used) {
                    bail!("{{{{ {used} }}}} is not a variable of this prompt");
                }
            }
            if text.trim().is_empty() {
                bail!("The prompt is empty");
            }
        }
        prompt.text = text.map(str::to_owned);
        prompt.problem = None;
        Ok(())
    }

    fn set_backend(&mut self, name: &str, spec: Option<&serde_json::Value>) -> Result<()> {
        let Some(spec) = spec else {
            if matches!(name, "claude" | "codex") {
                bail!("{name} is built in: it stays");
            }
            if name == "local" {
                bail!("local is the backend of the review role: choose another one first");
            }
            self.backends.retain(|b| b.name != name);
            return Ok(());
        };
        // A text is the name of a preset.
        let spec = match spec.as_str() {
            Some(preset) => match self.presets.iter().find(|p| p.name == preset) {
                Some(found) => found.spec.clone(),
                None => bail!("There is no preset {preset}"),
            },
            None => spec.clone(),
        };
        let mut info = bc_proto::BackendInfo {
            name: name.to_owned(),
            models: vec![],
            default_model: None,
            efforts: vec![],
            default_effort: None,
            spec: Some(spec.clone()),
        };
        if let Some(model) = spec.get("model").and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
            info.models = vec![model.to_owned()];
            info.default_model = Some(model.to_owned());
        }
        match self.backends.iter_mut().find(|b| b.name == name) {
            Some(old) => *old = info,
            None => self.backends.push(info),
        }
        Ok(())
    }
}

/// The names in `{{ name }}` of a text.
fn placeholders(text: &str) -> Vec<String> {
    text.split("{{")
        .skip(1)
        .filter_map(|rest| rest.split_once("}}"))
        .map(|(name, _)| name.trim().to_owned())
        .collect()
}

impl ConfigStore {
    /// Three prompts of the core, one preset and the two usual backends.
    pub fn sample() -> Self {
        let prompt = |key: &str, variables: &[&str], default: &str, description: &str| bc_proto::PromptInfo {
            key: key.into(),
            description: description.into(),
            default: default.into(),
            text: None,
            variables: variables.iter().map(|v| (*v).to_owned()).collect(),
            problem: None,
        };
        let backend = |name: &str, models: &[&str]| bc_proto::BackendInfo {
            name: name.into(),
            models: models.iter().map(|m| (*m).to_owned()).collect(),
            default_model: models.first().map(|m| (*m).to_owned()),
            efforts: vec![],
            default_effort: None,
            spec: None,
        };
        Self {
            prompts: vec![
                prompt(
                    "memory.extract",
                    &["transcript", "existing", "folders", "max"],
                    "Read the transcript of the work below and propose the memories worth keeping.\n\n{{ transcript }}\n\nAlready remembered:\n{{ existing }}\n\nFolders: {{ folders }}. At most {{ max }}.",
                    "Brief of the memory agent, that looks for memories to propose in work that ended.",
                ),
                prompt(
                    "memory.pick",
                    &["max"],
                    "Choose the memories relevant to the search. Answer JSON: {\"ids\": [...]}. At most {{ max }}.",
                    "System prompt of the model that chooses the memories relevant to a search.",
                ),
                prompt(
                    "hooks.deny_ask",
                    &[],
                    "Questions go through bcode ask, not AskUserQuestion.",
                    "Reason shown to Claude when AskUserQuestion is blocked in a session.",
                ),
            ],
            backends: vec![
                backend("claude", &["opus", "sonnet"]),
                backend("codex", &["gpt-5"]),
                bc_proto::BackendInfo {
                    spec: Some(
                        serde_json::json!({ "command": "sh", "env": { "values": { "TOKEN": "secret" } } }),
                    ),
                    ..backend("local", &[])
                },
            ],
            presets: vec![bc_proto::Preset {
                name: "aider".into(),
                spec: serde_json::json!({ "command": "aider", "args": ["--message", "{prompt}"] }),
            }],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_written_as_the_calendar_has_it() {
        assert_eq!(day_key(0), "1970-01-01");
        assert_eq!(day_key(1_766_448_000_000), "2025-12-23");
    }

    #[test]
    fn a_search_of_words_finds_what_has_them_in_either_language() {
        let mut store = MemoryStore::sample(1, 1_000_000_000_000);
        let Reply::Found(found) = store.handle(search("webhook", false), 0).unwrap() else { panic!() };
        assert_eq!(found.memories.len(), 1);
        assert_eq!(found.method, SearchMethod::Model);
        let Reply::Found(found) = store.handle(search("webhook", true), 0).unwrap() else { panic!() };
        assert_eq!(found.method, SearchMethod::Text);
        assert!(found.note.is_none());
    }

    #[test]
    fn a_draft_without_a_title_is_refused_by_the_core() {
        let mut store = MemoryStore::empty(1);
        let action = MemoryAction::Add { draft: draft(MemoryKind::Fact, " ", "x", None), pinned: false };
        assert!(store.handle(action, 0).is_err());
    }

    #[test]
    fn a_report_without_data_is_not_a_zero() {
        let now = 1_000 * DAY;
        let ledger = Ledger {
            runs: vec![Run {
                at: now - 1,
                project: 1,
                plan: None,
                task: None,
                session: "a".into(),
                role: "docs".into(),
                model: "opus".into(),
                usage: Usage { cost: None, tokens: None, unknown: 1 },
            }],
            projects: vec![(1, "one".into())],
        };
        let report = ledger.report(&UsageFilter::default(), UsageBy::Project, now);
        assert_eq!(report.total.cost, None);
        assert_eq!(report.total.unknown, 1);
    }

    fn search(query: &str, text_only: bool) -> MemoryAction {
        MemoryAction::Search { query: query.into(), kind: None, limit: None, text_only }
    }
}

/// The bot of the remote control, as Telegram would answer: a token that has
/// the shape of one is accepted, and a pairing is a new code.
#[derive(Default)]
pub struct TelegramBot {
    status: TelegramStatus,
    codes: u32,
}

/// The name of the bot that the fakes have.
pub const BOT: &str = "better_code_demo_bot";
/// The name of the account that the demo links.
#[cfg(feature = "driver")]
const USER: &str = "demo_user";

impl TelegramBot {
    #[cfg(any(test, feature = "driver"))]
    pub fn with(status: TelegramStatus) -> Self {
        Self { status, codes: 0 }
    }

    pub fn status(&self) -> TelegramStatus {
        self.status.clone()
    }

    /// The answer to an action of the user, which changes the status.
    pub fn handle(&mut self, action: &TelegramAction) -> Result<Reply> {
        match action {
            TelegramAction::SetToken { token } => {
                let shaped = token.0.split_once(':').is_some_and(|(id, secret)| {
                    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) && secret.len() > 10
                });
                if !shaped {
                    bail!("That is not a token of @BotFather: it looks like 123456:ABC-DEF…");
                }
                let needs_topics = self.status.needs_topics;
                self.status = TelegramStatus {
                    state: TelegramState::Unpaired,
                    bot: Some(BOT.into()),
                    user: None,
                    needs_topics,
                };
                Ok(Reply::Ok)
            }
            TelegramAction::Pair => {
                if matches!(self.status.state, TelegramState::Off | TelegramState::Failed { .. }) {
                    bail!("Connect a bot first");
                }
                self.codes += 1;
                let code = format!("{:06}", 482_913 + self.codes);
                Ok(Reply::TelegramPairing(TelegramPairing {
                    link: Secret(format!("https://t.me/{BOT}?start={code}")),
                    code: Secret(code),
                    until: now() + 10 * 60_000,
                }))
            }
            TelegramAction::Remove => {
                self.status = TelegramStatus::default();
                Ok(Reply::Ok)
            }
        }
    }
}

/// The status that the demo starts with: `BC_DEMO_TELEGRAM` picks one of
/// `off`, `connecting`, `failed`, `topics`, `unpaired`, and `ready` (the
/// default).
#[cfg(feature = "driver")]
pub fn demo_telegram(which: &str) -> TelegramStatus {
    let bot = Some(BOT.to_owned());
    let (state, bot, user, needs_topics) = match which {
        "off" => (TelegramState::Off, None, None, false),
        "connecting" => (TelegramState::Connecting, None, None, false),
        "failed" => (
            TelegramState::Failed { reason: "Telegram says the token was revoked.".into() },
            None,
            None,
            false,
        ),
        "topics" => (TelegramState::Unpaired, bot, None, true),
        "unpaired" => (TelegramState::Unpaired, bot, None, false),
        _ => (TelegramState::Ready, bot, Some(USER.to_owned()), false),
    };
    TelegramStatus { state, bot, user, needs_topics }
}
