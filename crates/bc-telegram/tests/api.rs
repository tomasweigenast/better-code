//! The client of Telegram, against the fake server of `tests/fake`.
//!
//! Nothing here talks to Telegram: the base is the fake, on 127.0.0.1.

#[path = "fake/mod.rs"]
mod fake;

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bc_telegram::api::{Api, Failure, parse_update, parse_updates, plain_text};
use bc_telegram::{Button, Buttons, Call, CallError, Icon, Incoming, Look, Outcome, Press, Sender};
use fake::{Fake, Reply, button_update, text_update, topic_update};
use serde_json::json;

const TOKEN: &str = "123456:TEST-token_abc";

fn client(fake: &Fake) -> (Api, Arc<AtomicBool>) {
    let stop = Arc::new(AtomicBool::new(false));
    (Api::new(&fake.url(), &fake.token(), stop.clone()), stop)
}

fn send(html: &str) -> Call {
    Call::Send {
        topic: Some(5),
        reply_to: None,
        html: html.to_owned(),
        buttons: Buttons::new(),
        silent: false,
    }
}

/// The argv of the curl processes that are running now.
fn running_curl_lines() -> Vec<String> {
    let out = Command::new("/bin/ps").args(["-axww", "-o", "command="]).output().expect("ps runs");
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.contains("curl")).map(str::to_owned).collect()
}

#[test]
fn the_token_is_not_in_the_arguments_of_curl_nor_in_an_error() {
    let fake = Fake::start(TOKEN);
    fake.set_poll_hold(Duration::from_secs(50));
    let (api, stop) = client(&fake);
    let polling = thread::spawn(move || api.get_updates(0));
    assert!(fake.wait_for("getUpdates", 1, Duration::from_secs(5)));

    // curl is running now, with the long poll in it: its arguments must be
    // the same whatever the token is.
    let lines = running_curl_lines();
    assert!(!lines.is_empty(), "curl is not running, so the check proves nothing");
    assert!(lines.iter().all(|l| !l.contains(TOKEN) && !l.contains("TEST-token")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("--config")), "{lines:?}");
    stop.store(true, Ordering::SeqCst);
    assert_eq!(polling.join().expect("the poll ends"), Err(Failure::Stopped));

    // A 400 that echoes the token: the error does not have it.
    let fake = Fake::start(TOKEN);
    fake.script("sendMessage", Reply::error(400, "Bad Request: echo 123456:TEST-token_abc"));
    let (api, _stop) = client(&fake);
    // A 400 is refused for good: it is not tried again.
    let Err(CallError::Refused(text)) = api.perform(42, &send("x")) else {
        panic!("a 400 is refused");
    };
    assert!(!text.contains("TEST-token"), "{text}");
    assert!(text.contains("Bad Request"), "{text}");

    // Nothing reached: curl's own message has no token either.
    let api = Api::new("http://127.0.0.1:1", TOKEN, Arc::new(AtomicBool::new(false)));
    let Err(Failure::Network { reason, .. }) = api.get_me() else {
        panic!("a closed port is a network failure");
    };
    assert!(!reason.contains("TEST-token"), "{reason}");
}

#[test]
fn special_characters_and_long_texts_arrive_as_they_were_sent() {
    let fake = Fake::start(TOKEN);
    let (api, _stop) = client(&fake);
    let mixed = "a\"\\\n🚀".repeat(800);
    assert_eq!(mixed.chars().count(), 4000);
    let tricky = "quote \" backslash \\ newline\nline tab\t emoji 🚀👩🏽‍💻 'single' é";
    for text in [mixed.as_str(), tricky] {
        assert!(matches!(api.perform(42, &send(text)), Ok(Outcome::Message(_))));
    }
    let sent = fake.calls("sendMessage");
    assert_eq!(sent[0].body["text"], mixed.as_str());
    assert_eq!(sent[1].body["text"], tricky);
    assert_eq!(sent[1].body["parse_mode"], "HTML");
    assert_eq!(sent[1].body["message_thread_id"], 5);
    assert_eq!(sent[1].body["link_preview_options"]["is_disabled"], true);
}

#[test]
fn a_flood_wait_is_respected_and_then_the_call_goes_on() {
    let fake = Fake::start(TOKEN);
    fake.script("sendMessage", Reply::flood(1));
    let (api, _stop) = client(&fake);
    let started = Instant::now();
    assert!(matches!(api.perform(42, &send("hi")), Ok(Outcome::Message(_))));
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(fake.count("sendMessage"), 2);
}

#[test]
fn a_text_telegram_cannot_parse_goes_again_as_plain_text() {
    let fake = Fake::start(TOKEN);
    fake.script("sendMessage", Reply::error(400, "Bad Request: can't parse entities: Can't find end tag"));
    let (api, _stop) = client(&fake);
    assert!(matches!(api.perform(42, &send("<b>Hi</b> &amp; &lt;x&gt;")), Ok(Outcome::Message(_))));
    let sent = fake.calls("sendMessage");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].body["parse_mode"], "HTML");
    assert!(sent[1].body.get("parse_mode").is_none());
    assert_eq!(sent[1].body["text"], "Hi & <x>");
}

#[test]
fn an_unchanged_edit_is_done_and_missing_things_and_blocked_bots_say_so() {
    let fake = Fake::start(TOKEN);
    fake.script("editMessageText", Reply::error(400, "Bad Request: message is not modified"));
    fake.script("deleteMessage", Reply::error(400, "Bad Request: message to delete not found"));
    fake.script("sendMessage", Reply::error(403, "Forbidden: bot was blocked by the user"));
    let (api, _stop) = client(&fake);
    let edit = Call::Edit { message: 3, html: "same".into(), buttons: Buttons::new() };
    assert_eq!(api.perform(42, &edit), Ok(Outcome::Ok));
    assert_eq!(api.perform(42, &Call::Delete { message: 3 }), Err(CallError::Gone));
    assert_eq!(api.perform(42, &send("x")), Err(CallError::Blocked));
    // The unchanged edit still sent its markup: empty buttons take the old ones away.
    assert_eq!(fake.calls("editMessageText")[0].body["reply_markup"]["inline_keyboard"], json!([]));
}

#[test]
fn a_send_whose_answer_was_lost_is_not_sent_again_but_an_edit_is() {
    let fake = Fake::start(TOKEN);
    fake.script("sendMessage", Reply::Drop);
    fake.script("editMessageText", Reply::Drop);
    let (api, _stop) = client(&fake);
    assert!(matches!(api.perform(42, &send("once")), Err(CallError::Unknown(_))));
    assert_eq!(fake.count("sendMessage"), 1, "the bot decides if it may be sent twice");
    let edit = Call::Edit { message: 3, html: "again".into(), buttons: Buttons::new() };
    assert_eq!(api.perform(42, &edit), Ok(Outcome::Ok));
    assert_eq!(fake.count("editMessageText"), 2);
}

#[test]
fn a_server_error_is_tried_again_only_if_it_can_not_do_it_twice() {
    let fake = Fake::start(TOKEN);
    fake.script("sendMessage", Reply::error(500, "Internal Server Error"));
    fake.script("deleteMessage", Reply::error(500, "Internal Server Error"));
    let (api, _stop) = client(&fake);
    assert!(matches!(api.perform(42, &send("once")), Err(CallError::Unknown(_))));
    assert_eq!(fake.count("sendMessage"), 1);
    assert_eq!(api.perform(42, &Call::Delete { message: 1 }), Ok(Outcome::Ok));
    assert_eq!(fake.count("deleteMessage"), 2);
}

#[test]
fn a_stop_is_prompt_during_a_long_poll() {
    let fake = Fake::start(TOKEN);
    fake.set_poll_hold(Duration::from_secs(50));
    let (api, stop) = client(&fake);
    let polling = thread::spawn(move || api.get_updates(0));
    assert!(fake.wait_for("getUpdates", 1, Duration::from_secs(5)));
    let stopping = Instant::now();
    stop.store(true, Ordering::SeqCst);
    assert_eq!(polling.join().expect("the poll ends"), Err(Failure::Stopped));
    assert!(stopping.elapsed() < Duration::from_secs(1), "took {:?}", stopping.elapsed());
}

#[test]
fn a_wrong_token_is_an_answer_of_telegram_not_a_network_loss() {
    let fake = Fake::start(TOKEN);
    let stop = Arc::new(AtomicBool::new(false));
    let api = Api::new(&fake.url(), "1:wrong", stop);
    let Err(Failure::Telegram { status, .. }) = api.get_me() else {
        panic!("the fake answers a wrong token");
    };
    assert_eq!(status, 401);
}

#[test]
fn icons_are_asked_once_and_the_emoji_of_each_state_is_used() {
    let fake = Fake::start(TOKEN);
    let (api, _stop) = client(&fake);
    let topic = |name: &str, icon| Call::CreateTopic { name: name.to_owned(), icon };
    assert!(matches!(api.perform(42, &topic("a", Icon::Active)), Ok(Outcome::Topic(_))));
    assert!(matches!(api.perform(42, &topic("b", Icon::Quiet)), Ok(Outcome::Topic(_))));
    assert_eq!(fake.count("getForumTopicIconStickers"), 1);
    let created = fake.calls("createForumTopic");
    assert_eq!(created[0].body["icon_custom_emoji_id"], "icon-fire");
    assert_eq!(created[1].body["icon_custom_emoji_id"], "icon-sleep");
}

#[test]
fn buttons_keep_their_look_and_their_data() {
    let fake = Fake::start(TOKEN);
    let (api, _stop) = client(&fake);
    let buttons: Buttons = vec![vec![
        Button { text: "Allow".into(), does: Press::Data("p:1".into()), look: Look::Good },
        Button { text: "Reject".into(), does: Press::Data("n:1".into()), look: Look::Bad },
        Button { text: "Open".into(), does: Press::Open("https://t.me/x".into()), look: Look::Plain },
    ]];
    let call = Call::Send { topic: None, reply_to: Some(9), html: "ask".into(), buttons, silent: true };
    assert!(matches!(api.perform(42, &call), Ok(Outcome::Message(_))));
    let body = &fake.calls("sendMessage")[0].body;
    let row = &body["reply_markup"]["inline_keyboard"][0];
    assert_eq!(row[0]["style"], "success");
    assert_eq!(row[0]["callback_data"], "p:1");
    assert_eq!(row[1]["style"], "danger");
    assert_eq!(row[2]["url"], "https://t.me/x");
    assert!(row[2].get("style").is_none());
    assert_eq!(body["reply_parameters"]["message_id"], 9);
    assert_eq!(body["reply_parameters"]["allow_sending_without_reply"], true);
    assert_eq!(body["disable_notification"], true);
}

#[test]
fn a_topic_opened_by_the_bot_is_not_a_reply_to_anything() {
    // The first message of a topic answers the service message that opened it.
    let opened = json!({ "message_id": 5, "forum_topic_created": { "name": "proj" } });
    let first = topic_update(1, 6, 5, Some(opened), "first");
    let Some(Incoming::Message { topic, reply_to, text, .. }) = parse_update(&first) else {
        panic!("a message of a topic is understood");
    };
    assert_eq!((topic, reply_to, text.as_deref()), (Some(5), None, Some("first")));

    // A real reply inside the topic is one.
    let answered = json!({ "message_id": 6, "text": "question" });
    let reply = topic_update(2, 7, 5, Some(answered), "answer");
    let Some(Incoming::Message { reply_to, .. }) = parse_update(&reply) else {
        panic!("a reply is understood");
    };
    assert_eq!(reply_to, Some(6));

    // The root of a topic is not a reply even without the service message.
    let root = json!({ "message_id": 5, "text": "root" });
    let at_root = topic_update(3, 8, 5, Some(root), "again");
    let Some(Incoming::Message { reply_to, .. }) = parse_update(&at_root) else {
        panic!("a message is understood");
    };
    assert_eq!(reply_to, None);
}

#[test]
fn messages_and_buttons_are_understood_and_others_are_skipped() {
    let text = text_update(10, 3, "hello");
    let Some(Incoming::Message { from, id, topic, reply_to, at, text }) = parse_update(&text) else {
        panic!("a text message is understood");
    };
    assert_eq!(from, Sender { id: 42, name: "Tomas".into(), chat: 42, private: true });
    assert_eq!((id, topic, reply_to, at), (3, None, None, 1_700_000_000_000));
    assert_eq!(text.as_deref(), Some("hello"));

    let press = button_update(11, "q1", 3, "p:7");
    let Some(Incoming::Button { query, message, data, .. }) = parse_update(&press) else {
        panic!("a button press is understood");
    };
    assert_eq!((query.as_str(), message, data.as_str()), ("q1", Some(3), "p:7"));

    // An edit of a message, and a button with no data, are not for the bot.
    let edited = json!({ "update_id": 12, "edited_message": { "message_id": 3 } });
    assert!(parse_update(&edited).is_none());
    let game = json!({ "update_id": 13, "callback_query": { "id": "q2", "from": { "id": 42 } } });
    assert!(parse_update(&game).is_none());

    // The offset goes past every update, including the skipped ones.
    let batch = json!([text_update(20, 1, "a"), edited, text_update(22, 2, "b")]);
    let (items, next) = parse_updates(&batch).expect("a list of updates");
    assert_eq!(items.len(), 2);
    assert_eq!(next, Some(23));
    assert_eq!(parse_updates(&json!([])).expect("an empty list"), (vec![], None));
}

#[test]
fn a_group_message_is_not_private() {
    let mut update = text_update(1, 1, "hi");
    update["message"]["chat"] = json!({ "id": -100, "type": "supergroup", "title": "team" });
    let Some(Incoming::Message { from, .. }) = parse_update(&update) else {
        panic!("a group message is understood");
    };
    assert!(!from.private);
    assert_eq!(from.chat, -100);
}

#[test]
fn the_plain_text_of_html_drops_tags_and_decodes_entities() {
    assert_eq!(
        plain_text("<b>a</b> &amp; &lt;b&gt; &#39;q&#39; &#x41; &unknown; 5 < 6"),
        "a & <b> 'q' A &unknown; 5 < 6"
    );
    assert_eq!(plain_text("<a href=\"https://x.y\">link</a>"), "link");
}

#[test]
fn a_file_is_sent_whole_and_its_name_can_only_be_a_name() {
    let fake = Fake::start(TOKEN);
    let (api, _stop) = client(&fake);
    // More than what curl asks a permission for, with what forms and configs use.
    let text = format!("@/etc/passwd;type=x \"q\" \\ é\n{}END", "+line\n".repeat(300_000));
    let call =
        Call::Document { topic: Some(5), name: "a\";type=text/html/../b c.diff".into(), text: text.clone() };
    assert!(matches!(api.perform(42, &call), Ok(Outcome::Message(_))));
    let sent = fake.calls("sendDocument").remove(0).body;
    let sent = sent.as_str().expect("a form");
    assert!(sent.contains(&text));
    assert!(sent.contains("filename=\"a--type-text-html-..-b-c.diff\""), "{}", &sent[..600]);
    for field in ["name=\"chat_id\"\r\n\r\n42", "name=\"message_thread_id\"\r\n\r\n5"] {
        assert!(sent.contains(field), "no {field:?} in {}", &sent[..600]);
    }
}

#[test]
fn a_file_whose_answer_was_lost_is_not_sent_again() {
    let fake = Fake::start(TOKEN);
    fake.script("sendDocument", Reply::Drop);
    let (api, _stop) = client(&fake);
    let call = Call::Document { topic: None, name: "a.diff".into(), text: "+a".into() };
    assert!(matches!(api.perform(42, &call), Err(CallError::Unknown(_))));
    assert_eq!(fake.count("sendDocument"), 1);
}
