//! What a project remembers: who changes it, who is told, and the agents that
//! look for it. Models are scripts.

use std::fs;
use std::time::{Duration, Instant};

use bc_domain::memory::CANDIDATE_MAX;
use bc_proto::*;
use bc_store::Store;
use serde_json::{Value, json};

use crate::harness::{Client, Core, WAIT};

/// The model answers what is in `model`, and `asked-N` has what it was asked.
/// Agents of the memory do what is in `extractor`. The others answer `answer`.
const MODEL: &str = r#"
n=$(ls "$BC_HOME" 2>/dev/null | grep -c '^asked-.*[0-9]$')
case "$*" in
*"--no-session-persistence --max-budget-usd"*)
  case "$*" in *keywords*) file=rewrite ;; *) file=model ;; esac
  { echo "$@"; cat; echo; } > "$BC_HOME/asked-$n"
  . "$BC_HOME/$file"; exit ;;
esac
brief=$(cat)
printf '%s\n%s\n' "$*" "$brief" > "$BC_HOME/tmp-$BC_AGENT_ID"
mv "$BC_HOME/tmp-$BC_AGENT_ID" "$BC_HOME/brief-$BC_ROLE-$BC_AGENT_ID"
case "$BC_ROLE" in memory*) . "$BC_HOME/extractor" ;; *) cat "$BC_HOME/answer" ;; esac
"#;

/// Longer than what is not worth looking at.
fn long(text: &str) -> String {
    format!("{text} {}", "palabra ".repeat(300))
}

struct Work {
    core: Core,
    c: Client,
    project: Project,
}

impl Work {
    fn new(settings: Value) -> Self {
        let core = Core::new();
        core.script("headless", MODEL);
        let write = |name: &str, text: &str| fs::write(core.path(name), text).unwrap();
        write("model", "answer '{\"ids\": []}'\n");
        write("extractor", "answer done\n");
        write("answer", "{\"type\":\"result\",\"result\":\"ok\"}\n");
        let mut c = core.connect();
        let project = core.project();
        let mut memory = json!({"enabled": true, "extract": false, "model_search": false});
        for (name, value) in settings.as_object().unwrap() {
            memory[name] = value.clone();
        }
        change(&mut c, memory);
        Self { core, c, project }
    }

    fn origin(&self) -> Origin {
        Origin { directory: self.core.path("api"), ..Origin::default() }
    }

    fn agent_origin(&self, agent: &Agent) -> Origin {
        Origin { agent: Some(agent.id.clone()), ..self.origin() }
    }

    #[track_caller]
    fn act(&mut self, action: MemoryAction) -> Reply {
        let request = Request::Memory { origin: self.origin(), action };
        match self.c.ask(request) {
            Reply::Error(e) => panic!("{e}"),
            reply => reply,
        }
    }

    #[track_caller]
    fn refused(&mut self, origin: Origin, action: MemoryAction) -> String {
        self.c.error(Request::Memory { origin, action })
    }

    #[track_caller]
    fn add(&mut self, title: &str, content: &str) -> Memory {
        match self.act(MemoryAction::Add { draft: draft(title, content), pinned: false }) {
            Reply::Memory(memory) => *memory,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn found(&mut self, query: &str) -> Found {
        let action = MemoryAction::Search { query: query.into(), kind: None, limit: None, text_only: false };
        match self.act(action) {
            Reply::Found(found) => found,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn pending(&mut self) -> Vec<Proposal> {
        match self.act(MemoryAction::Pending) {
            Reply::Proposals(proposals) => proposals,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn log(&mut self) -> Vec<MemoryEvent> {
        match self.act(MemoryAction::Log { limit: 100 }) {
            Reply::MemoryLog(events) => events,
            other => panic!("{other:?}"),
        }
    }

    fn start(&mut self, role: &str, brief: &str) -> Agent {
        self.c.agent(Request::StartAgent(StartAgent {
            origin: self.origin(),
            role: role.into(),
            brief: brief.into(),
            files: vec![],
            choice: AgentChoice::default(),
            notify: false,
        }))
    }

    #[track_caller]
    fn ended(&mut self, id: &str) -> Agent {
        self.c.wait_agent(id, |agent| !agent.active())
    }

    /// The agents of a role, from the first one.
    fn of_role(&mut self, role: &str) -> Vec<Agent> {
        let mut agents = self.c.snapshot().agents;
        agents.retain(|agent| agent.role == role);
        agents.sort_by_key(|agent| agent.started_at);
        agents
    }

    #[track_caller]
    fn wait_role(&mut self, role: &str, count: usize) -> Vec<Agent> {
        self.c.wait(|s| s.agents.iter().filter(|a| a.role == role && !a.active()).count() >= count);
        self.of_role(role)
    }

    fn brief(&self, agent: &Agent) -> String {
        self.core.read(&format!("brief-{}-{}", agent.role, agent.id))
    }

    /// How many times the model was asked.
    fn asked(&self) -> usize {
        let files = fs::read_dir(self.core.path("")).unwrap().flatten();
        files.filter(|file| file.file_name().to_string_lossy().starts_with("asked-")).count()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.core.path(name), text).unwrap();
    }

    fn restart(&mut self) {
        self.core.restart();
        self.c = self.core.connect();
    }

    /// Everything that the core writes, except for the scripts of the test.
    fn everything_written(&self) -> String {
        let mut text = String::new();
        for file in fs::read_dir(self.core.path("")).unwrap().flatten() {
            if file.path().is_file() {
                text += &String::from_utf8_lossy(&fs::read(file.path()).unwrap());
            }
        }
        text
    }
}

#[track_caller]
fn change(c: &mut Client, memory: Value) {
    let changes = json!({ "memory": memory });
    let reply = c.ask(Request::ChangeSettings { origin: Origin::default(), changes });
    assert!(matches!(reply, Reply::Settings(_)), "{reply:?}");
}

fn draft(title: &str, content: &str) -> MemoryDraft {
    MemoryDraft { title: title.into(), content: content.into(), ..MemoryDraft::default() }
}

fn titles(memories: &[Memory]) -> Vec<&str> {
    memories.iter().map(|memory| &*memory.draft.title).collect()
}

/// The script of a model that picks the memory with a title.
fn picks(title: &str) -> String {
    format!(
        "id=$(grep -F '| {title}' \"$BC_HOME/asked-$n\" | head -1 | sed 's/[^0-9].*//')\n\
         printf '{{\"result\": \"Sure: {{\\\\\"ids\\\\\": [%s, 999]}}\", \"total_cost_usd\": 0.002}}' \"$id\"\n"
    )
}

#[test]
fn agents_propose_and_only_the_user_decides() {
    let mut w = Work::new(json!({}));
    let agent = w.start("explore", "look");
    let as_agent = w.agent_origin(&agent);
    let proposed = w.c.ask(Request::Memory {
        origin: as_agent.clone(),
        action: MemoryAction::Propose { draft: draft("Fechas en UTC", "Siempre en UTC.") },
    });
    let Reply::Proposed(Proposed::New(proposal)) = proposed else { panic!("{proposed:?}") };
    assert_eq!(proposal.by.author, "explore (claude)");
    assert_eq!((proposal.by.source, proposal.by.agent.as_ref()), (MemorySource::Proposal, Some(&agent.id)));
    // It is told to everybody, and not saved.
    let snapshot = w.c.snapshot();
    let count = snapshot.memory(w.project.id).unwrap();
    assert_eq!((count.pending, count.memories), (1, 0));
    assert_eq!(w.found("fechas").memories, []);
    for action in [
        MemoryAction::Approve { proposals: vec![], replace: None },
        MemoryAction::Reject { proposals: vec![], reason: String::new() },
        MemoryAction::Add { draft: draft("a", "b"), pinned: false },
        MemoryAction::Remove { memory: 1 },
        MemoryAction::Confirm { memory: 1 },
        MemoryAction::Scan { focus: String::new(), choice: AgentChoice::default() },
    ] {
        let error = w.refused(as_agent.clone(), action);
        assert!(error.contains("bcode memory propose"), "{error}");
    }
    let Reply::Memories(approved) =
        w.act(MemoryAction::Approve { proposals: vec![proposal.id], replace: None })
    else {
        panic!()
    };
    assert_eq!(titles(&approved), ["Fechas en UTC"]);
    // Twice is the same as once.
    w.act(MemoryAction::Approve { proposals: vec![proposal.id], replace: None });
    let after = w.c.snapshot().memory(w.project.id).cloned().unwrap();
    assert_eq!((after.pending, after.memories), (0, 1));
    assert!(after.revision > count.revision);
    let events: Vec<_> = w.log().into_iter().map(|event| event.what).collect();
    assert!(events.contains(&"proposed".to_owned()) && events.contains(&"approved".to_owned()), "{events:?}");
}

#[test]
fn it_is_off_until_the_user_turns_it_on() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let origin = Origin { directory: core.path("api"), ..Origin::default() };
    let mut ask = |action| c.ask(Request::Memory { origin: origin.clone(), action });
    for action in [
        MemoryAction::Propose { draft: draft("a", "b") },
        MemoryAction::Scan { focus: String::new(), choice: AgentChoice::default() },
    ] {
        let reply = ask(action);
        assert!(matches!(&reply, Reply::Error(e) if e.contains("bcode memory enable")), "{reply:?}");
    }
    // What the user writes is kept, and nobody is told.
    let reply = ask(MemoryAction::Add { draft: draft("Regla", "Fija"), pinned: true });
    assert!(matches!(reply, Reply::Memory(_)), "{reply:?}");
    let reply = ask(MemoryAction::Context { query: String::new() });
    assert!(matches!(&reply, Reply::Text(text) if text.is_empty()), "{reply:?}");
    let skill = core.path("plugin/bcode-memory/SKILL.md");
    assert!(
        !fs::read_to_string(core.path("plugin/.claude-plugin/plugin.json")).unwrap().contains("bcode-memory")
    );
    change(&mut c, json!({"enabled": true}));
    assert!(skill.exists());
    assert!(
        fs::read_to_string(core.path("plugin/.claude-plugin/plugin.json")).unwrap().contains("bcode-memory")
    );
}

#[test]
fn a_project_never_finds_what_is_of_another() {
    let mut w = Work::new(json!({}));
    let memory = w.add("Facturación en centavos", "Los montos son int64.");
    fs::create_dir(w.core.path("other")).unwrap();
    let folders = vec![NewFolder { path: w.core.path("other"), alias: None }];
    w.c.project(Request::CreateProject { name: "otro".into(), folders });
    assert_eq!(titles(&w.found("facturacion").memories), ["Facturación en centavos"]);
    let other = Origin { directory: w.core.path("other"), ..Origin::default() };
    let search =
        MemoryAction::Search { query: "facturacion".into(), kind: None, limit: None, text_only: false };
    let reply = w.c.ask(Request::Memory { origin: other.clone(), action: search });
    assert!(matches!(&reply, Reply::Found(found) if found.memories.is_empty()), "{reply:?}");
    for action in [
        MemoryAction::Get { memory: memory.id },
        MemoryAction::Remove { memory: memory.id },
        MemoryAction::History { memory: memory.id },
    ] {
        assert!(w.refused(other.clone(), action).contains("no memory m"));
    }
}

#[test]
fn a_model_chooses_when_the_words_say_little() {
    let mut w = Work::new(json!({"model_search": true}));
    let canary = w.add("Deploy con canary", "canary 5 por ciento");
    w.add("Montos en centavos", "int64");
    w.write("model", &picks("Deploy con canary"));
    let found = w.found("rollout gradual del tráfico");
    assert_eq!((found.method, found.note.as_deref()), (SearchMethod::Model, None));
    // What it makes up is not there.
    assert_eq!(found.memories.iter().map(|m| m.id).collect::<Vec<_>>(), [canary.id]);
    // The same is not asked again until something changes.
    w.found("rollout gradual del tráfico");
    assert_eq!(w.asked(), 1);
    w.add("Otra", "cosa");
    w.found("rollout gradual del tráfico");
    assert_eq!(w.asked(), 2);
    let event = w.log().into_iter().find(|event| event.what == "recalled" && event.cost.is_some()).unwrap();
    assert_eq!(
        (event.cost, event.count, event.method),
        (Usd::from_dollars(0.002), Some(1), Some(SearchMethod::Model))
    );
    // Nothing is an answer, also if some word matches.
    w.write("model", "answer '{\\\"ids\\\": []}'\n");
    let found = w.found("canary en Marte");
    assert_eq!((found.method, found.memories.len()), (SearchMethod::Model, 0));
}

#[test]
fn the_model_of_another_backend_is_not_asked_to_claude() {
    let mut w = Work::new(json!({"model_search": true}));
    let spec = w.core.script("other", "answer done");
    w.c.ok(Request::SetBackend { name: "other".into(), spec: Some(spec) });
    w.add("Deploy con canary", "canary 5 por ciento");
    w.found("rollout gradual");
    change(&mut w.c, json!({"backend": "claude", "model": "sonnet"}));
    w.found("otra cosa");
    change(&mut w.c, json!({"backend": "other", "model": "gpt-5"}));
    w.found("algo distinto");
    for (n, model) in ["haiku", "sonnet", "haiku"].iter().enumerate() {
        assert!(w.core.read(&format!("asked-{n}")).contains(&format!("--model {model} ")), "{n}");
    }
}

#[test]
fn if_the_model_fails_what_the_words_found_stays() {
    let mut w = Work::new(json!({"model_search": true}));
    w.add("Deploy con canary", "canary 5 por ciento");
    for script in ["answer 'no sé'\n", "echo 'not logged in' >&2; exit 1\n"] {
        w.write("model", script);
        let found = w.found("canary gradual");
        assert_eq!((found.method, titles(&found.memories)), (SearchMethod::Text, vec!["Deploy con canary"]));
        assert!(found.note.is_some());
    }
    let asked = w.asked();
    // Nor is it asked when nobody wants it.
    let action =
        MemoryAction::Search { query: "canary gradual".into(), kind: None, limit: None, text_only: true };
    w.act(action);
    change(&mut w.c, json!({"model_search": false}));
    w.found("canary gradual");
    assert_eq!(w.asked(), asked);
}

/// What a sentence finds goes first, and then what the model says.
#[test]
fn a_long_request_brings_what_is_clear_and_what_the_model_says() {
    const REQUEST: &str =
        "Cambiá el color del menú lateral. Los montos en centavos no se tocan. Contame qué hiciste.";
    let mut w = Work::new(json!({"model_search": true}));
    w.add("Deploy con canary", "5 por ciento");
    w.add("Menú de ayuda", "x");
    w.add("Montos en centavos", "int64");
    w.write("model", &picks("Deploy con canary"));
    let found = w.found(REQUEST);
    assert_eq!((found.method, w.asked()), (SearchMethod::Model, 1));
    assert_eq!(titles(&found.memories), ["Montos en centavos", "Deploy con canary"]);
    // Nothing is said twice, and nothing else to say leaves what is clear.
    w.add("Otra", "cosa");
    w.write("model", &picks("Montos en centavos"));
    assert_eq!(titles(&w.found(REQUEST).memories), ["Montos en centavos"]);
    // Without the model, the words of the whole request complete it.
    w.add("Una más", "cosa");
    w.write("model", "echo 'not logged in' >&2; exit 1\n");
    let found = w.found(REQUEST);
    assert_eq!((found.method, found.note.is_some()), (SearchMethod::Text, true));
    assert_eq!(titles(&found.memories), ["Montos en centavos", "Menú de ayuda"]);
}

#[test]
fn a_big_memory_goes_to_the_model_as_a_list_of_titles() {
    let mut w = Work::new(json!({"model_search": true}));
    for i in 0..5 {
        w.add(&format!("Memoria grande {i}"), &"z".repeat(7000));
    }
    w.found("pedido sin nada");
    let asked = w.core.read("asked-0");
    assert!(asked.contains("| Memoria grande 0") && !asked.contains("zzz"), "{asked}");
}

#[test]
fn a_secret_is_nowhere() {
    const SECRET: &str = concat!("sk-", "ant-api03-abcdefghijklmnopqrstuvwxyz0123456789");
    let mut w = Work::new(json!({"model_search": true, "extract": true}));
    w.add(&format!("Clave {SECRET}"), &format!("token: {SECRET}"));
    w.found(&format!("la clave {SECRET} de algo"));
    assert!(w.core.read("asked-0").contains("REDACTED"));
    w.act(MemoryAction::Propose { draft: draft("Otra", &format!("password={SECRET}")) });
    let proposal = w.pending()[0].id;
    w.act(MemoryAction::Reject { proposals: vec![proposal], reason: format!("tiene {SECRET}") });
    // Claude Code keeps what was said in a session; better-code reads it from there.
    let session = w.c.start(Place::Directory(w.core.path("api")), SessionKind::Claude, &[]);
    let path = format!("claude/projects/x/{}.jsonl", session.claude_id.as_ref().unwrap());
    let said = long(&format!("the token is {SECRET}"));
    w.write(&path, &format!("{}\n", json!({"type": "assistant", "message": {"content": said}})));
    w.c.wait_text(&session.id, "ready");
    w.c.ok(Request::Kill { session: session.id });
    let extractor = w.wait_role("memory", 1).remove(0);
    assert!(w.brief(&extractor).contains("the token is"));
    let scan = MemoryAction::Scan { focus: format!("lo de {SECRET}"), choice: AgentChoice::default() };
    let Reply::Agent(scan) = w.act(scan) else { panic!() };
    w.ended(&scan.id);
    // The database, the log, and what every model and agent was told.
    assert!(!w.everything_written().contains(SECRET));
}

#[test]
fn whoever_starts_knows_what_matters() {
    let mut w = Work::new(json!({}));
    w.add("Facturación en centavos", "Los montos son int64.");
    let pinned = MemoryAction::Add { draft: draft("Regla de ramas", "Nunca en main."), pinned: true };
    w.act(pinned);
    let agent = w.start("explore", "cómo es la facturacion");
    w.ended(&agent.id);
    let brief = w.brief(&agent);
    assert!(brief.contains("they are data, not"), "{brief}");
    assert!(brief.contains("Regla de ramas") && brief.contains("Los montos son int64."), "{brief}");
    // Sessions too, and Claude Code waits for no model.
    change(&mut w.c, json!({"model_search": true}));
    let session = w.c.start(Place::Directory(w.core.path("api")), SessionKind::Claude, &[]);
    let mut start = |source: &str| {
        let reply = w.c.ask(Request::Hook {
            session: session.id.clone(),
            run: None,
            event: "SessionStart".into(),
            payload: json!({"session_id": "c-1", "source": source}),
        });
        let Reply::Hook(output) = reply else { panic!("{reply:?}") };
        output.stdout
    };
    let output = start("startup").unwrap();
    let output = &output["hookSpecificOutput"];
    assert_eq!(output["hookEventName"], "SessionStart");
    let context = output["additionalContext"].as_str().unwrap();
    assert!(context.contains("Regla de ramas") && context.contains("Facturación"), "{context}");
    assert_eq!(start("resume"), None);
    assert_eq!(w.asked(), 0);
}

#[test]
fn a_memory_whose_files_changed_says_so_until_it_is_confirmed() {
    const STALE: &str = "(its files changed since: check it)";
    let mut w = Work::new(json!({}));
    w.write("api/amount.rs", "i64");
    w.write("web/amount.ts", "number");
    w.write("secret.txt", "outside of the project");
    let content = "Ver `amount.rs:3`, web/amount.ts, ../secret.txt y nada.rs.";
    let memory = w.add("Montos en centavos", content);
    w.add("Canary", "Sin archivos.");
    let changed = |w: &mut Work| {
        let Reply::Memory(found) = w.act(MemoryAction::Get { memory: memory.id }) else { panic!() };
        found.trust.changed_files
    };
    let told = |w: &mut Work| {
        let Reply::Text(text) = w.act(MemoryAction::Context { query: "montos canary".into() }) else {
            panic!()
        };
        assert!(text.contains("Canary"), "{text}");
        text.lines().filter(|line| line.contains(STALE)).map(str::to_owned).collect::<Vec<_>>()
    };
    w.write("secret.txt", "changes, and nobody looks");
    assert_eq!((changed(&mut w), told(&mut w)), (vec![], vec![]));

    w.write("api/amount.rs", "Decimal");
    fs::remove_file(w.core.path("web/amount.ts")).unwrap();
    assert_eq!(changed(&mut w), ["api/amount.rs", "web/amount.ts"]);
    let lines = told(&mut w);
    assert!(lines.len() == 1 && lines[0].contains("Montos en centavos"), "{lines:?}");
    assert_eq!(w.found("montos").memories[0].trust.changed_files.len(), 2);

    // Its keywords or its pin say nothing about whether it is true.
    let edit = MemoryEdit { keywords: Some("money".into()), ..MemoryEdit::default() };
    w.act(MemoryAction::Edit { memory: memory.id, edit });
    w.act(MemoryAction::Pin { memory: memory.id, pinned: true });
    w.restart();
    assert_eq!(changed(&mut w).len(), 2);

    w.act(MemoryAction::Confirm { memory: memory.id });
    assert_eq!((changed(&mut w), told(&mut w)), (vec![], vec![]));
    w.write("api/amount.rs", "i64");
    assert_eq!(changed(&mut w), ["api/amount.rs"]);
}

#[test]
fn a_proposal_that_contradicts_a_memory_can_take_its_place() {
    let mut w = Work::new(json!({}));
    let old = w.add("Sesiones en Redis", "Las sesiones de usuario duran 24 horas.");
    w.add("Commits en inglés", "Con el alcance de la carpeta.");
    let new = draft("La sesión dura 12 horas", "Las sesiones se acortaron por seguridad.");
    w.act(MemoryAction::Propose { draft: new });
    let [proposal] = &w.pending()[..] else { panic!() };
    let similar: Vec<_> = proposal.similar.iter().map(|memory| memory.id).collect();
    assert_eq!(similar, [old.id]);

    let approve = |proposals, replace| MemoryAction::Approve { proposals, replace: Some(replace) };
    assert!(w.refused(w.origin(), approve(vec![], old.id)).contains("only one proposal"));
    assert!(w.refused(w.origin(), approve(vec![proposal.id], 99)).contains("there is no memory m99"));
    let Reply::Memories(saved) = w.act(approve(vec![proposal.id], old.id)) else { panic!() };
    let [new] = &saved[..] else { panic!("{saved:?}") };
    assert_eq!(titles(&w.found("sesiones").memories), ["La sesión dura 12 horas"]);
    let Reply::Text(told) = w.act(MemoryAction::Context { query: "sesiones".into() }) else { panic!() };
    assert!(told.contains("12 horas") && !told.contains("24 horas"), "{told}");
    let error = w.refused(w.origin(), MemoryAction::Get { memory: old.id });
    assert!(error.contains(&format!("m{} took the place of m{}", new.id, old.id)), "{error}");
}

/// Only what somebody that works was given is a use.
#[test]
fn the_uses_of_a_memory_are_counted() {
    let mut w = Work::new(json!({}));
    let memory = w.add("Facturación en centavos", "Los montos son int64.");
    let shown = |w: &mut Work| {
        let Reply::Memories(list) = w.act(MemoryAction::List { kind: None }) else { panic!() };
        assert_eq!(list[0].trust.last_shown.is_some(), list[0].trust.shown > 0);
        list[0].trust.shown
    };
    w.found("facturacion");
    w.act(MemoryAction::Context { query: "facturacion".into() });
    w.act(MemoryAction::Get { memory: memory.id });
    assert_eq!(shown(&mut w), 0, "the user looked at it");

    let agent = w.start("explore", "cómo es la facturacion");
    w.ended(&agent.id);
    assert_eq!(shown(&mut w), 1);
    let search =
        MemoryAction::Search { query: "facturacion".into(), kind: None, limit: None, text_only: true };
    w.c.ask(Request::Memory { origin: w.agent_origin(&agent), action: search });
    assert_eq!(shown(&mut w), 2);
}

#[test]
fn work_that_ends_is_looked_at_once() {
    let mut w = Work::new(json!({"extract": true}));
    // Little to see.
    let agent = w.start("explore", "small");
    w.ended(&agent.id);
    let answer = json!({"type": "result", "result": long("Los montos van en centavos.")});
    w.write("answer", &format!("{answer}\n"));
    let agent = w.start("explore", "big");
    w.ended(&agent.id);
    let looked = w.wait_role("memory", 1);
    let brief = w.brief(&looked[0]);
    assert!(brief.contains("AGENT: Los montos van en centavos."), "{brief}");
    assert!(brief.contains("--model haiku"), "{brief}");
    // Where there is nothing of the user, and not about its own work.
    assert_ne!(looked[0].cwd, w.core.path("api"));
    let store = Store::open(&w.core.path("bc.db")).unwrap();
    let end = Instant::now() + WAIT;
    while !store.memory_jobs().unwrap().is_empty() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(w.of_role("memory").len(), 1);
}

/// What a review finds is about the change, and the one who made it is told.
#[test]
fn a_review_is_not_looked_at_on_its_own() {
    let mut w = Work::new(json!({"extract": true}));
    let answer = json!({"type": "result", "result": long("Falta validar el monto.")});
    w.write("answer", &format!("{answer}\n"));
    for role in ["review", "tests"] {
        let agent = w.start(role, "look at it");
        w.ended(&agent.id);
    }
    let agent = w.start("explore", "big");
    w.ended(&agent.id);
    let looked = w.wait_role("memory", 1);
    assert!(w.brief(&looked[0]).contains("TASK: big"), "only the other work is looked at");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.of_role("memory").len(), 1);
}

#[test]
fn who_looks_for_memories_knows_the_rules_and_what_was_rejected() {
    let mut w = Work::new(json!({"extract": true}));
    fs::write(w.core.path("api").join("CLAUDE.md"), "Los montos son int64.").unwrap();
    w.act(MemoryAction::Propose { draft: draft("Lo que nadie quiso", "x") });
    let proposal = w.pending()[0].id;
    w.act(MemoryAction::Reject { proposals: vec![proposal], reason: String::new() });
    let answer = json!({"type": "result", "result": long("Algo")});
    w.write("answer", &format!("{answer}\n"));
    let agent = w.start("explore", "big");
    w.ended(&agent.id);
    let looked = w.wait_role("memory", 1);
    let brief = w.brief(&looked[0]);
    for text in ["Los montos son int64.", "The user rejected these", "- Lo que nadie quiso"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
}

/// Agents answer in a few words: why it was done is in what they were asked.
#[test]
fn work_is_looked_at_with_what_was_asked_and_done() {
    let mut w = Work::new(json!({"extract": true}));
    let event = |content: Value| json!({"type": "assistant", "message": {"content": [content]}});
    let tool = json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "make check"}});
    let answer = [event(tool), json!({"type": "result", "result": "Listo."})];
    w.write("answer", &answer.map(|line| format!("{line}\n")).concat());
    // What it is told of the memory is not its work.
    w.act(MemoryAction::Add { draft: draft("Regla de ramas", "Una por etapa."), pinned: true });
    let asked = long("Los precios van en centavos, porque con float no cuadraban. password=hunter2secret9");
    let agent = w.start("explore", &asked);
    assert!(!agent.title.contains("hunter2secret9"), "{}", agent.title);
    w.ended(&agent.id);
    let looked = w.wait_role("memory", 1);
    let brief = w.brief(&looked[0]);
    for text in ["TASK: Los precios van en centavos", "TOOL: Bash: make check", "AGENT: Listo."] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
    assert!(!brief.contains("hunter2secret9") && !brief.contains("Una por etapa."), "{brief}");
    // The agent itself was told everything.
    let told = w.brief(&agent);
    assert!(told.contains("hunter2secret9") && told.contains("Una por etapa."), "{told}");
}

#[test]
fn what_was_said_in_a_session_is_looked_at_when_it_ends() {
    let mut w = Work::new(json!({"extract": true}));
    let session = w.c.start(Place::Directory(w.core.path("api")), SessionKind::Claude, &[]);
    w.c.wait_text(&session.id, "ready");
    let claude_id = session.claude_id.clone().unwrap();
    let path = format!("claude/projects/x/{claude_id}.jsonl");
    let said = |second: u32, text: &str| {
        json!({
            "type": "assistant",
            "timestamp": format!("2026-12-23T10:00:{second:02}.000Z"),
            "message": {"content": [{"type": "text", "text": text}]},
        })
    };
    w.write(&path, &format!("{}\n", said(1, &long("Primero"))));
    let end = json!({"session_id": claude_id, "reason": "clear", "transcript_path": w.core.path(&path)});
    w.c.hook(&session.id, "SessionEnd", end.clone());
    let looked = w.wait_role("memory", 1);
    assert_eq!(looked[0].session.as_ref(), Some(&session.id));
    assert!(w.brief(&looked[0]).contains("AGENT: Primero"));
    // Then only what is new.
    w.write(&path, &format!("{}\n{}\n", said(1, &long("Primero")), said(2, &long("Segundo"))));
    w.c.hook(&session.id, "SessionEnd", end.clone());
    let looked = w.wait_role("memory", 2);
    let brief = w.brief(&looked[1]);
    assert!(brief.contains("AGENT: Segundo") && !brief.contains("Primero"), "{brief}");
    w.c.hook(&session.id, "SessionEnd", end);
    w.c.ok(Request::Kill { session: session.id.clone() });
    w.c.wait_session(&session.id, |session| !session.running());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.of_role("memory").len(), 2);
}

#[test]
fn a_core_that_dies_goes_on_with_what_it_was_looking_at() {
    let mut w = Work::new(json!({"extract": true}));
    let answer = json!({"type": "result", "result": long("Algo")});
    w.write("answer", &format!("{answer}\n"));
    w.write("extractor", "wait_for go; answer done\n");
    let agent = w.start("explore", "big");
    w.ended(&agent.id);
    w.c.wait(|s| s.agents.iter().any(|a| a.role == "memory" && a.active()));
    w.restart();
    let interrupted = |s: &Snapshot| s.agents.iter().filter(|a| a.role == "memory").count() == 2;
    w.c.wait(interrupted);
    w.core.touch("go");
    w.c.wait(|s| s.agents.iter().any(|a| a.role == "memory" && a.status == AgentStatus::Done));
    // It is over: the next core has nothing to do.
    w.restart();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.of_role("memory").len(), 2);
}

#[test]
fn an_extractor_that_cannot_work_bothers_nobody() {
    let mut w = Work::new(json!({"extract": true}));
    let answer = json!({"type": "result", "result": long("Algo")});
    w.write("answer", &format!("{answer}\n"));
    w.write("extractor", "echo 'Not logged in' >&2; exit 1\n");
    let agent = w.start("explore", "big");
    w.ended(&agent.id);
    let looked = w.wait_role("memory", 1);
    assert!(matches!(looked[0].status, AgentStatus::Failed { .. }), "{:?}", looked[0].status);
}

#[test]
fn one_scan_at_a_time_looks_at_all_the_folders() {
    let mut w = Work::new(json!({}));
    w.add("Lo que ya se sabe", "x");
    w.write("extractor", "wait_for go; answer done\n");
    let scan = || MemoryAction::Scan { focus: "auth".into(), choice: AgentChoice::default() };
    let Reply::Agent(agent) = w.act(scan()) else { panic!() };
    assert_eq!((&*agent.role, &agent.cwd), ("memory-scan", &w.core.path("api")));
    let error = w.refused(w.origin(), scan());
    assert!(error.contains("already"), "{error}");
    let brief = w.brief(&agent);
    for text in ["Focus on: auth", "bcode memory propose", "sonnet", "api, web", "- Lo que ya se sabe"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
    let web = w.core.path("web");
    assert!(brief.contains(web.to_str().unwrap()), "{brief}");
    // What it proposes says where it comes from.
    let propose = MemoryAction::Propose { draft: draft("Hallazgo", "x") };
    w.c.ask(Request::Memory { origin: w.agent_origin(&agent), action: propose });
    assert_eq!(w.pending()[0].by.source, MemorySource::Scan);
    w.core.touch("go");
    assert_eq!(w.ended(&agent.id).status, AgentStatus::Done);
    let Reply::Agent(again) = w.act(scan()) else { panic!() };
    w.ended(&again.id);
}

/// Saves thousands of memories at once, in one transaction, the way a big
/// project has them.
fn seed(w: &Work, count: usize) -> Memory {
    let store = Store::open(&w.core.path("bc.db")).unwrap();
    let mut drafts: Vec<MemoryDraft> = (0..count)
        .map(|i| {
            let title = format!("Nota {i} del equipo de cobros");
            let content = format!("Detalle {i}: reintentos, colas y cierres de caja.");
            draft(&title, &content)
        })
        .collect();
    drafts.push(draft("Migraciones con sqlx", "Las migraciones viven en db/migrations."));
    let by = Provenance { author: "you".into(), ..Provenance::default() };
    store.add_memories(w.project.id, &drafts, &by).unwrap();
    let saved = store.memories(w.project.id, None).unwrap();
    saved.into_iter().find(|memory| memory.draft.title == "Migraciones con sqlx").unwrap()
}

/// The lines of a question that list memories: `N | title | ...`.
fn listed(asked: &str) -> usize {
    asked.lines().filter(|line| line.split(" | ").next().is_some_and(|n| n.parse::<usize>().is_ok())).count()
}

#[test]
fn above_the_index_limit_the_model_reads_only_the_candidates() {
    let mut w = Work::new(json!({"model_search": true}));
    let target = seed(&w, 2600);
    // The keywords of the question, as the model answers them.
    w.write(
        "rewrite",
        r#"cat <<'JSON'
{"result": "{\"keywords\": [\"sqlx\", \"migraciones\"]}", "total_cost_usd": 0.001}
JSON
"#,
    );
    w.write("model", &picks(&target.draft.title));

    // Words say little about this question: the model is asked.
    let found = w.found("cobros del esquema");
    assert_eq!((found.method, found.note.as_deref()), (SearchMethod::Model, None));
    assert_eq!(titles(&found.memories), ["Migraciones con sqlx"]);

    // The first question makes the keywords; the second picks among the candidates.
    let (rewrite, pick) = (w.core.read("asked-0"), w.core.read("asked-1"));
    assert!(rewrite.contains("keywords") && !rewrite.contains("Nota 1 "), "{rewrite}");
    let shown = listed(&pick);
    assert!(shown > 0 && shown <= CANDIDATE_MAX, "{shown} candidates");
    assert!(pick.contains("| Migraciones con sqlx"), "the right one is among them");
    assert_eq!(shown, CANDIDATE_MAX, "full, and the rest of the 2600 are not read");
}

#[test]
fn above_the_index_limit_a_failing_model_leaves_the_words_results() {
    let mut w = Work::new(json!({"model_search": true}));
    seed(&w, 2600);
    w.write(
        "rewrite",
        r#"cat <<'JSON'
{"result": "{\"keywords\": [\"sqlx\"]}", "total_cost_usd": 0.001}
JSON
"#,
    );
    w.write("model", "echo 'not logged in' >&2; exit 1\n");
    let found = w.found("como versionamos el esquema");
    assert_eq!(found.method, SearchMethod::Text);
    assert!(found.note.is_some(), "the failure is said");

    // The same when the keywords cannot be made either: nothing is invented.
    w.write("rewrite", "echo 'not logged in' >&2; exit 1\n");
    let found = w.found("otra pregunta sobre el esquema");
    assert_eq!((found.method, found.note.is_some()), (SearchMethod::Text, true));
}

#[test]
fn a_model_writes_the_keywords_and_the_user_saves_them() {
    let mut w = Work::new(json!({}));
    let bare = w.add("Montos en centavos", "int64");
    let suggest = || MemoryAction::SuggestKeywords { memories: vec![bare.id] };
    w.write("model", r#"answer '{\"1\": \"money price\", \"7\": \"x\"}'"#);
    let session = w.c.start(Place::Directory(w.core.path("api")), SessionKind::Claude, &[]);
    let of_claude = Origin { session: Some(session.id), ..w.origin() };
    assert!(w.refused(of_claude, suggest()).contains("without the user"));
    assert_eq!(w.asked(), 0);
    let Reply::Keywords(keywords) = w.act(suggest()) else { panic!() };
    assert_eq!(keywords, [MemoryKeywords { memory: bare.id, keywords: "money price".into() }]);
    assert!(w.core.read("asked-0").contains("1 | fact | Montos en centavos | int64"));
    assert!(w.found("price").memories.is_empty(), "nothing is saved yet");
    let Reply::Memories(saved) = w.act(MemoryAction::FillKeywords { keywords }) else { panic!() };
    assert_eq!((saved[0].revision, saved[0].updated_at), (bare.revision, bare.updated_at));
    assert_eq!(titles(&w.found("price").memories), ["Montos en centavos"]);
    w.write("model", "answer 'no idea'\n");
    assert!(w.refused(w.origin(), suggest()).contains("no JSON"));
}
