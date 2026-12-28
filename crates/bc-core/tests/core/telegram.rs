//! The Telegram remote control, as the app sees it: through the socket, with
//! the core's bot talking to the fake Telegram of this process. Nothing
//! reaches the real Telegram, and no test waits for the 30 seconds of a ring.

mod work;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::{Value, json};

use crate::fake::{Fake, button_update, text_update};
use crate::harness::{Client, Core, WAIT};

/// A token of the right shape. The fake takes calls for it only.
const TOKEN: &str = "123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw";
/// The name that the fake gives its bot.
const BOT: &str = "bcode_test_bot";
/// The user that the fake's messages come from.
const USER: i64 = 42;

/// The bot sends one message a second after the first ones, so what comes after
/// many of them takes a while.
const PATIENCE: Duration = Duration::from_secs(30);

static NEXT: AtomicI64 = AtomicI64::new(1);

/// Unix seconds now: a message older than five minutes is only sent when asked.
fn date() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// A number for an update, or a message, that is new to the bot.
fn next() -> i64 {
    NEXT.fetch_add(1, Ordering::SeqCst)
}

fn user(core: &Core) -> Origin {
    Origin { directory: core.path("api"), ..Origin::default() }
}

fn from_session(core: &Core, session: &str) -> Origin {
    Origin { session: Some(session.into()), directory: core.path("api"), ..Origin::default() }
}

/// A message of the user in a topic of the project.
fn in_topic(topic: i64, text: &str) -> Value {
    let id = next();
    json!({
        "update_id": id,
        "message": {
            "message_id": id,
            "message_thread_id": topic,
            "is_topic_message": true,
            "date": date(),
            "from": { "id": USER, "is_bot": false, "first_name": "Tomas" },
            "chat": { "id": USER, "type": "private", "first_name": "Tomas" },
            "text": text,
        },
    })
}

/// A message from `from`, in the chat `chat` of kind `kind`: a stranger, or a group.
fn message(from: i64, chat: i64, kind: &str, text: &str) -> Value {
    let id = next();
    json!({
        "update_id": id,
        "message": {
            "message_id": id,
            "date": 1_700_000_000,
            "from": { "id": from, "is_bot": false, "first_name": "Other" },
            "chat": { "id": chat, "type": kind, "title": "grupo" },
            "text": text,
        },
    })
}

fn set_token(c: &mut Client, core: &Core) {
    c.ok(Request::Telegram {
        origin: user(core),
        action: TelegramAction::SetToken { token: Secret(TOKEN.into()) },
    });
}

fn pair(c: &mut Client, core: &Core) -> TelegramPairing {
    match c.ask(Request::Telegram { origin: user(core), action: TelegramAction::Pair }) {
        Reply::TelegramPairing(pairing) => pairing,
        other => panic!("{other:?}"),
    }
}

/// Sets the token, pairs the user with the code, and waits until it is Ready.
fn paired(core: &Core, c: &mut Client, fake: &Fake) -> TelegramPairing {
    set_token(c, core);
    c.wait(|s| s.telegram.state == TelegramState::Unpaired);
    let pairing = pair(c, core);
    fake.push_update(text_update(next(), next(), &format!("/start {}", pairing.code.0)));
    c.wait(|s| s.telegram.state == TelegramState::Ready);
    pairing
}

/// Every message and topic that the fake created, with the id it gave each
/// one: the ids count up from 1000, one for each of them, in the order they came.
fn created(fake: &Fake) -> Vec<(i64, String, Value)> {
    let mut id = 1000;
    let mut out = vec![];
    for request in fake.requests() {
        if matches!(request.method.as_str(), "sendMessage" | "sendDocument" | "createForumTopic") {
            id += 1;
            out.push((id, request.method, request.body));
        }
    }
    out
}

/// The topic of the project `tienda` (the inbox is another one). It waits for
/// the bot to write in it: before that, the bot may not know its id yet.
fn topic_of(fake: &Fake) -> i64 {
    let find = || {
        created(fake)
            .into_iter()
            .find(|(_, method, body)| method == "createForumTopic" && body["name"] == "tienda")
            .map(|(id, _, _)| id)
    };
    let written = |topic| fake.calls("sendMessage").iter().any(|r| r.body["message_thread_id"] == topic);
    wait_until("no topic for tienda", || find().is_some_and(written));
    find().unwrap()
}

/// The message of a button whose callback data contains `data`, with its id and
/// the data. A message that was edited has the buttons it has now. It waits for
/// the bot to show it.
fn wait_button(fake: &Fake, data: &str) -> (i64, String, String) {
    let end = Instant::now() + PATIENCE;
    loop {
        let mut ids = 1000;
        let mut cards = vec![];
        for request in fake.requests() {
            let id = match request.method.as_str() {
                "sendMessage" | "sendDocument" | "createForumTopic" => {
                    ids += 1;
                    ids
                }
                "editMessageText" => request.body["message_id"].as_i64().unwrap_or_default(),
                _ => continue,
            };
            // The buttons of this message are the ones it has at the time.
            cards.retain(|(card, _, _)| *card != id);
            let rows =
                request.body["reply_markup"]["inline_keyboard"].as_array().cloned().unwrap_or_default();
            for button in rows.iter().filter_map(Value::as_array).flatten() {
                let callback = button["callback_data"].as_str().unwrap_or_default().to_owned();
                let text = button["text"].as_str().unwrap_or_default().to_owned();
                cards.push((id, callback, text));
            }
        }
        if let Some((id, callback, text)) =
            cards.into_iter().rev().find(|(_, callback, _)| callback.contains(data))
        {
            return (id, callback, text);
        }
        assert!(Instant::now() < end, "no button with {data:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Presses a button that the bot showed.
fn press(fake: &Fake, data: &str) {
    let (message, callback, _) = wait_button(fake, data);
    fake.push_update(button_update(next(), &format!("cb{}", next()), message, &callback));
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until the fake has sent a message with `needle` in its text.
fn wait_sent(fake: &Fake, needle: &str) {
    let end = Instant::now() + PATIENCE;
    loop {
        let sent = fake
            .calls("sendMessage")
            .iter()
            .any(|r| r.body["text"].as_str().is_some_and(|text| text.contains(needle)));
        if sent {
            return;
        }
        assert!(Instant::now() < end, "no message with {needle:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A Claude session of the project, started and announced by its hook.
fn claude(c: &mut Client, folder: FolderId) -> String {
    let session = c.start(Place::Folder(folder), SessionKind::Claude, &[]);
    c.hook(&session.id, "SessionStart", json!({}));
    c.wait_text(&session.id, "ready");
    session.id
}

/// Opens a permission dialog with a hook that waits in its own connection, as
/// Claude Code does. The connection must stay open.
fn open_dialog(core: &Core, c: &mut Client, session: &str, command: &str) -> (Client, u64) {
    let mut hook = core.connect();
    let payload = json!({"tool_name": "Bash", "tool_input": {"command": command}});
    let request =
        Request::Hook { session: session.into(), run: None, event: "PermissionRequest".into(), payload };
    send(&mut hook.0, &request).unwrap();
    let shown = c.wait_session(session, |s| s.live.permission.as_ref().is_some_and(|p| p.summary == command));
    (hook, shown.live.permission.unwrap().id)
}

/// What the waiting hook was told: `allow` or `deny`.
fn decision(hook: &mut Client) -> String {
    match receive::<Reply>(&mut hook.0).unwrap() {
        Some(Reply::Hook(output)) => {
            let stdout = output.stdout.expect("a decision");
            stdout["hookSpecificOutput"]["decision"]["behavior"].as_str().unwrap().to_owned()
        }
        other => panic!("{other:?}"),
    }
}

fn token_file(core: &Core) -> std::path::PathBuf {
    core.path("telegram.token")
}

#[test]
fn pairing_takes_only_the_code_from_the_user() {
    let core_fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&core_fake.url());
    let mut c = core.connect();
    set_token(&mut c, &core);
    let status = c.wait(|s| s.telegram.state == TelegramState::Unpaired).telegram;
    assert_eq!(status.bot.as_deref(), Some(BOT));
    let pairing = pair(&mut c, &core);
    assert_eq!(pairing.link.0, format!("https://t.me/{BOT}?start={}", pairing.code.0));
    // The code is unguessable and only uses what a /start parameter takes.
    assert_eq!(pairing.code.0.len(), 32);
    assert!(pairing.code.0.bytes().all(|b| b.is_ascii_alphanumeric()));

    // A stranger without the code, a group with it, and a wrong code are ignored.
    core_fake.push_update(message(99, 99, "private", "/start"));
    core_fake.push_update(message(USER, -100, "supergroup", &format!("/start {}", pairing.code.0)));
    core_fake.push_update(message(USER, USER, "private", "/start nope"));
    core_fake.push_update(message(USER, USER, "private", &format!("/start {}", pairing.code.0)));
    let status = c.wait(|s| s.telegram.state == TelegramState::Ready).telegram;
    assert!(status.user.is_some());
    // The code works once: later it does not make a stranger the user.
    core_fake.push_update(message(98, 98, "private", &format!("/start {}", pairing.code.0)));
    core_fake.push_update(message(USER, USER, "private", "hola"));
    let answered = |r: &crate::fake::Request| r.body["reply_parameters"].is_object();
    wait_until("the user got no answer", || core_fake.calls("sendMessage").iter().any(answered));
    // Nothing is said to the stranger or to the group.
    assert!(core_fake.calls("sendMessage").iter().all(|r| r.body["chat_id"] == USER));
}

#[test]
fn a_message_in_a_topic_reaches_the_session() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    let session = claude(&mut c, project.folders[0].id);
    fake.wait_for("createForumTopic", 1, WAIT);
    let topic = topic_of(&fake);
    fake.push_update(in_topic(topic, "hola desde el telefono"));
    c.wait_text(&session, "hola desde el telefono");
}

#[test]
fn an_allowed_permission_follows_a_button_and_only_once() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    let session = claude(&mut c, project.folders[0].id);
    let (mut hook, permission) = open_dialog(&core, &mut c, &session, "ls");
    press(&fake, &format!("p:{session}:{permission}:y"));
    assert_eq!(decision(&mut hook), "allow");
    c.wait_session(&session, |s| s.live.permission.is_none());
}

#[test]
fn a_button_of_an_old_permission_does_nothing_even_after_a_restart() {
    let fake = Fake::start(TOKEN);
    let mut core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    let session = claude(&mut c, project.folders[0].id);
    let (mut first, old) = open_dialog(&core, &mut c, &session, "ls");
    let old_button = format!("p:{session}:{old}:y");
    // As a phone that still shows the card: the bot takes the buttons away once it is answered.
    let (message, callback, _) = wait_button(&fake, &old_button);
    let press_old = || {
        let answered = fake.calls("answerCallbackQuery").len();
        fake.push_update(button_update(next(), &format!("cb{}", next()), message, &callback));
        wait_until("the button was not answered", || fake.calls("answerCallbackQuery").len() > answered);
    };
    press_old();
    assert_eq!(decision(&mut first), "allow");

    let (_second, now) = open_dialog(&core, &mut c, &session, "rm x");
    assert_ne!(old, now);
    press_old();
    thread::sleep(Duration::from_millis(100));
    let shown = c.snapshot().session(&session).and_then(|s| s.live.permission.clone());
    assert_eq!(shown.map(|p| p.id), Some(now), "the old button answered the dialog of now");

    drop(c);
    core.restart();
    let mut c = core.connect();
    c.wait(|s| s.telegram.state == TelegramState::Ready);
    let (_third, newest) = open_dialog(&core, &mut c, &session, "git push");
    assert_ne!(newest, now);
    press_old();
    thread::sleep(Duration::from_millis(100));
    let shown = c.snapshot().session(&session).and_then(|s| s.live.permission.clone());
    assert_eq!(shown.map(|p| p.id), Some(newest), "the old button answered after a restart");
}

#[test]
fn a_question_is_answered_from_a_button() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    let session = claude(&mut c, project.folders[0].id);
    let choices = Choices { options: vec!["Rojo".into(), "Azul".into()], recommended: 0, many: false };
    let question = c.question(Request::Ask {
        origin: from_session(&core, &session),
        text: "Which color?".into(),
        choices: Some(choices),
        risks: None,
    });
    press(&fake, &format!("q:{}:1", question.id));
    let answer = c.ask(Request::WaitAnswer { question: question.id, millis: 5000 });
    assert!(matches!(answer, Reply::Answer(Some(ref text)) if text.contains("Azul")), "{answer:?}");
}

#[test]
fn the_core_asks_for_approval_through_the_bot() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    // An agent that asks to run `make`: the core asks the user, and the bot shows it.
    let script = r#"
expect() { read -r line || exit 8; case "$line" in *"$1"*) ;; *) echo "expected $1, got $line" >&2; exit 7;; esac; }
reply() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
request() { printf '{"jsonrpc":"2.0","id":"p","method":"session/request_permission","params":{"sessionId":"s","toolCall":{"kind":"execute","rawInput":{"command":"make","cwd":"/x"}},"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}\n'; }
expect initialize; reply 1 '{"protocolVersion":1}'
expect session/new; reply 2 '{"sessionId":"s"}'
expect set_mode; reply 3 '{}'
expect session/prompt
request; expect '"optionId":"once"'"#;
    let mut spec = core.script("acp", script);
    spec["transport"] = "acp".into();
    c.ok(Request::SetBackend { name: "acp".into(), spec: Some(spec) });
    let origin = Origin { directory: core.path("api"), ..Origin::default() };
    let start = StartAgent {
        origin,
        role: "implement".into(),
        brief: "build".into(),
        files: vec![],
        choice: AgentChoice { backend: Some("acp".into()), ..AgentChoice::default() },
        notify: false,
    };
    c.agent(Request::StartAgent(start));
    let question = c.wait(|s| s.questions.iter().any(|q| q.text.contains("make"))).questions.remove(0);
    press(&fake, &format!("q:{}:0", question.id));
    let answer = c.ask(Request::WaitAnswer { question: question.id, millis: 5000 });
    assert!(matches!(answer, Reply::Answer(Some(ref text)) if text.contains("Allow once")), "{answer:?}");
}

#[test]
fn a_long_answer_arrives_whole_in_pieces() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    let session = claude(&mut c, project.folders[0].id);
    c.hook(&session, "UserPromptSubmit", json!({"prompt": "explain"}));
    let long = format!("{} FIN", "palabra ".repeat(900));
    c.hook(&session, "Stop", json!({ "last_assistant_message": long }));
    wait_sent(&fake, "FIN");
    let texts: Vec<String> = fake
        .calls("sendMessage")
        .iter()
        .filter_map(|r| r.body["text"].as_str().map(str::to_owned))
        .filter(|t| t.contains("palabra"))
        .collect();
    assert!(texts.len() >= 2, "one message for {} characters", long.len());
    assert!(texts.iter().all(|t| t.chars().count() <= 4096));
    let words: usize = texts.iter().map(|t| t.matches("palabra").count()).sum();
    assert_eq!(words, 900, "some of the answer did not arrive");
}

#[test]
fn interrupt_stops_a_working_session_with_one_escape() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    let session = claude(&mut c, project.folders[0].id);
    fake.wait_for("createForumTopic", 2, WAIT);
    // Only a session that got a message from Telegram can be stopped from there.
    fake.push_update(in_topic(topic_of(&fake), "haz algo largo"));
    c.wait_text(&session, "haz algo largo");
    c.hook(&session, "UserPromptSubmit", json!({"prompt": "haz algo largo"}));
    c.wait_session(&session, |s| s.live.state == Activity::Working);
    press(&fake, &format!("x:{session}:"));
    c.wait_session(&session, |s| s.live.state == Activity::Idle);
    // The script reads whole lines, so the escape waits in the terminal until a
    // line ends: a newline from an attached client lets it through.
    core.connect().attach(&session, 80, 24).write("\r");
    // The escapes that start and end a paste are not the interrupt. What the
    // script wrote may come a moment after the core says that it is idle.
    let pasted = [&b"\x1b[200~"[..], &b"\x1b[201~"[..]];
    let end = Instant::now() + WAIT;
    loop {
        let typed = fs::read(core.path("input")).unwrap_or_default();
        let loose = (0..typed.len())
            .filter(|&i| typed[i] == 0x1b && !pasted.iter().any(|mark| typed[i..].starts_with(mark)))
            .count();
        if loose == 1 {
            break;
        }
        assert!(Instant::now() < end, "{typed:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_restart_repeats_nothing_and_creates_no_topic_again() {
    let fake = Fake::start(TOKEN);
    let mut core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    claude(&mut c, project.folders[0].id);
    // The board of the project is the last thing that is sent at the start.
    assert!(fake.wait_for("pinChatMessage", 1, WAIT));
    thread::sleep(Duration::from_millis(300));
    let before = (fake.count("createForumTopic"), fake.count("sendMessage"));
    drop(c);
    core.restart();
    thread::sleep(Duration::from_millis(1500));
    let mut c = core.connect();
    c.wait(|s| s.telegram.state == TelegramState::Ready);
    thread::sleep(Duration::from_millis(1000));
    let after = (fake.count("createForumTopic"), fake.count("sendMessage"));
    assert_eq!(after.0, before.0, "a topic was created again");
    assert_eq!(after.1, before.1, "a message was sent again");
}

#[test]
fn removing_leaves_no_token_and_no_memory_and_the_core_ends_when_idle() {
    let fake = Fake::start(TOKEN);
    let mut core = Core::with_telegram(&fake.url());
    let mut c = core.connect();
    paired(&core, &mut c, &fake);
    assert!(token_file(&core).exists());
    drop(c);
    // Nothing keeps it, once the bot runs: it does not end while idle.
    core.restart_idle(Duration::from_millis(300));
    thread::sleep(Duration::from_millis(1500));
    assert!(!core.finished(), "the core ended with a token");

    let mut c = core.connect();
    c.wait(|s| s.telegram.state == TelegramState::Ready);
    c.ok(Request::Telegram { origin: user(&core), action: TelegramAction::Remove });
    c.wait(|s| s.telegram.state == TelegramState::Off);
    assert!(!token_file(&core).exists());
    drop(c);
    core.wait_finished();
}

#[test]
fn the_token_file_is_private_and_wide_permissions_are_fixed() {
    let fake = Fake::start(TOKEN);
    let mut core = Core::with_telegram(&fake.url());
    let mut c = core.connect();
    set_token(&mut c, &core);
    c.wait(|s| s.telegram.state == TelegramState::Unpaired);
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&token_file(&core)), 0o600);
    drop(c);
    fs::set_permissions(token_file(&core), fs::Permissions::from_mode(0o644)).unwrap();
    core.restart();
    let mut c = core.connect();
    c.wait(|s| s.telegram.state == TelegramState::Unpaired);
    assert_eq!(mode(&token_file(&core)), 0o600);
}

#[test]
fn the_token_is_never_written_out() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let mut c = core.connect();
    // Listens from the start, as the app does: what it hears is what it can read.
    let mut heard = core.connect();
    assert!(matches!(heard.ask(Request::Subscribe), Reply::Snapshot(_)));
    // The part after the colon is the secret; the bot id is public.
    let secret = TOKEN.split_once(':').unwrap().1.to_owned();

    let pairing = paired(&core, &mut c, &fake);
    // Polls to see the arguments of the processes that talk to Telegram.
    for _ in 0..10 {
        let listing = Command::new("ps").args(["-axww", "-o", "args="]).output().unwrap();
        let listing = String::from_utf8_lossy(&listing.stdout).into_owned();
        for line in listing.lines().filter(|l| l.contains("curl")) {
            assert!(!line.contains(&secret), "the token is in the arguments: {line}");
            assert!(!line.contains(&pairing.code.0), "the code is in the arguments: {line}");
        }
        thread::sleep(Duration::from_millis(30));
    }

    let snapshot = serde_json::to_string(&c.snapshot()).unwrap();
    assert!(!snapshot.contains(&secret) && !snapshot.contains(&pairing.code.0));
    let export = match c.ask(Request::ExportConfig) {
        Reply::Text(text) => text,
        other => panic!("{other:?}"),
    };
    assert!(!export.contains(&secret) && !export.contains(&pairing.code.0));
    // Everything the subscriber heard after its snapshot.
    let mut events = String::new();
    while let Ok(Some(event)) = receive::<Event>(&mut heard.0) {
        events += &serde_json::to_string(&event).unwrap();
        if events.contains("\"state\":\"ready\"") {
            break;
        }
    }
    assert!(events.contains("ready"), "no status was heard");
    assert!(!events.contains(&secret) && !events.contains(&pairing.code.0));
    // The file is there, as the only place that has the token.
    assert!(fs::read_to_string(token_file(&core)).unwrap().contains(&secret));
}

#[test]
fn a_session_cannot_set_the_remote_control_up() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let project = core.project();
    let mut c = core.connect();
    let session = claude(&mut c, project.folders[0].id);
    let error = c.error(Request::Telegram {
        origin: from_session(&core, &session),
        action: TelegramAction::SetToken { token: Secret(TOKEN.into()) },
    });
    assert!(error.contains("only the user"), "{error}");
    let error =
        c.error(Request::Telegram { origin: from_session(&core, &session), action: TelegramAction::Pair });
    assert!(error.contains("only the user"), "{error}");
    assert!(!token_file(&core).exists());
    assert_eq!(c.snapshot().telegram.state, TelegramState::Off);
    assert_eq!(fake.count("getMe"), 0);
}

#[test]
fn a_bad_token_is_refused_without_repeating_it() {
    let fake = Fake::start(TOKEN);
    let core = Core::with_telegram(&fake.url());
    let mut c = core.connect();
    let bad = "123:oops-this-is-not-it";
    let error = c.error(Request::Telegram {
        origin: user(&core),
        action: TelegramAction::SetToken { token: Secret(format!("  {bad}  ")) },
    });
    assert!(error.contains("BotFather"), "{error}");
    assert!(!error.contains(bad));
    assert!(!token_file(&core).exists());
}
