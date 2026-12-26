//! Tests of the messages: valid by Telegram's rules, within the limits, and
//! the same for the same input. Many inputs come from a fixed generator.

use std::path::PathBuf;

use serde_json::json;

use bc_proto::{
    Activity, Choices, Live, Permission, Project, ProjectConfig, Session, SessionKind, SessionStatus,
    Snapshot,
};

use super::check::{Rng, check, check_message, random_markdown, random_text};
use super::*;

fn permission(tool: &str, summary: &str) -> Permission {
    Permission { id: 7, tool: tool.into(), summary: summary.into(), can_remember: false }
}

fn choices(options: &[&str], recommended: usize, many: bool) -> Choices {
    Choices { options: options.iter().map(|o| (*o).to_owned()).collect(), recommended, many }
}

fn html_of(messages: &[String]) -> String {
    messages.join("\n\n")
}

#[test]
fn markdown_output_is_always_valid() {
    let mut rng = Rng::new(1);
    for _ in 0..400 {
        let pieces = rng.below(120);
        let text = random_markdown(&mut rng, pieces);
        for message in markdown(&text) {
            check_message(&message);
        }
    }
}

#[test]
fn markdown_long_input_is_split_and_stays_valid() {
    let mut rng = Rng::new(2);
    for _ in 0..20 {
        let text = random_markdown(&mut rng, 3000);
        let messages = markdown(&text);
        assert!(messages.len() >= 2, "a long text is in one message");
        for message in &messages {
            check_message(message);
        }
    }
}

#[test]
fn markdown_blank_text_gives_no_message() {
    assert!(markdown("").is_empty());
    assert!(markdown("  \n\t \n").is_empty());
    assert!(markdown("```\n```").is_empty());
}

#[test]
fn markdown_code_block_is_reopened_with_its_language() {
    let body: String = (0..600).map(|i| format!("let value_{i} = {i};\n")).collect();
    let text = format!("```rust\n{body}```");
    let messages = markdown(&text);
    assert!(messages.len() >= 2);
    for message in &messages {
        check_message(message);
        assert!(message.starts_with(r#"<pre><code class="language-rust">"#), "{message}");
        assert!(message.ends_with("</code></pre>"), "{message}");
    }
}

#[test]
fn markdown_emoji_heavy_text_fits_telegram() {
    let text = "😀👨\u{200d}👩 ".repeat(1500);
    let messages = markdown(&text);
    assert!(messages.len() >= 2);
    for message in &messages {
        check_message(message);
    }
}

#[test]
fn markdown_formats_what_claude_writes() {
    let html = html_of(&markdown("# Title\n**bold** and *it* and ~~gone~~ and `x<y`"));
    assert!(html.contains("<b>Title</b>"), "{html}");
    assert!(html.contains("<b>bold</b>"), "{html}");
    assert!(html.contains("<i>it</i>"), "{html}");
    assert!(html.contains("<s>gone</s>"), "{html}");
    assert!(html.contains("<code>x&lt;y</code>"), "{html}");
}

#[test]
fn markdown_keeps_names_and_arithmetic_as_text() {
    let html = html_of(&markdown("snake_case_name and 2 * 3 * 4 and **/*.rs"));
    assert_eq!(html, "snake_case_name and 2 * 3 * 4 and **/*.rs");
}

#[test]
fn markdown_links_are_only_web_addresses() {
    let html = html_of(&markdown("[a](https://x.y) [b](javascript:alert(1))"));
    assert!(html.contains(r#"<a href="https://x.y">a</a>"#), "{html}");
    assert!(!html.contains("href=\"javascript"), "{html}");
    assert!(html.contains("b (javascript:alert(1))"), "{html}");
}

#[test]
fn markdown_raw_html_is_text() {
    assert_eq!(html_of(&markdown("<script>x</script>")), "&lt;script&gt;x&lt;/script&gt;");
}

#[test]
fn markdown_nested_lists_and_tasks() {
    let html = html_of(&markdown("- a\n  - b\n    - c\n1. one\n2. two\n- [x] done\n- [ ] todo"));
    for line in ["• a", "  ◦ b", "    ▪ c", "1. one", "2. two", "☑ done", "☐ todo"] {
        assert!(html.contains(line), "missing {line:?} in {html}");
    }
}

#[test]
fn markdown_table_is_aligned_or_one_item_per_row() {
    let small = html_of(&markdown("| a | b |\n|:--|--:|\n| 1 | 22 |"));
    assert!(small.starts_with("<pre>") && small.contains("22"), "{small}");
    let wide_cell = "x".repeat(30);
    let wide = html_of(&markdown(&format!("| name | value |\n|---|---|\n| {wide_cell} | {wide_cell} |")));
    assert!(wide.starts_with("• <b>"), "{wide}");
    assert!(wide.contains("value: "), "{wide}");
}

#[test]
fn markdown_quotes_do_not_nest() {
    let html = html_of(&markdown("> a\n>> b"));
    assert_eq!(html.matches("<blockquote>").count(), 1, "{html}");
    assert!(html.contains("&gt; b"), "{html}");
}

#[test]
fn markdown_unclosed_fence_is_code_to_the_end() {
    assert_eq!(html_of(&markdown("```\nabc")), "<pre>abc</pre>");
}

#[test]
fn turn_is_at_least_one_message() {
    let messages = turn("alpha", None, "");
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("ended without text"), "{messages:?}");
    check_message(&messages[0]);
}

#[test]
fn turn_header_goes_on_the_first_message_only() {
    let text: String = (0..800).map(|i| format!("paragraph {i} with words\n\n")).collect();
    let messages = turn("alpha", Some("do the thing"), &text);
    assert!(messages.len() >= 2);
    assert!(messages[0].starts_with("<b>alpha</b>"), "{}", messages[0]);
    assert!(messages[0].contains("do the thing"), "{}", messages[0]);
    for message in &messages[1..] {
        assert!(!message.contains("<b>alpha</b>"));
        check_message(message);
    }
}

#[test]
fn permission_shows_the_whole_command_when_it_fits() {
    let text = permission_text("rm -rf build");
    assert!(text.contains("<pre>rm -rf build</pre>"), "{text}");
    assert!(!text.contains("Cut"), "{text}");
    check_message(&text);
}

fn permission_text(summary: &str) -> String {
    super::permission("alpha", &permission("Bash", summary))
}

#[test]
fn permission_long_summary_says_at_the_top_what_is_missing() {
    let summary: String = (0..10_000).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
    let text = permission_text(&summary);
    check_message(&text);
    assert!(text.starts_with("<b>⚠ Cut:</b>"), "{}", &text[..80.min(text.len())]);
    assert!(text.contains("of 10000 characters"), "{text}");
}

#[test]
fn permission_says_when_bc_already_shortened_it() {
    let text = permission_text("curl https://x.y/very-long…");
    assert!(text.contains("Shortened before it got here"), "{text}");
    check_message(&text);
}

#[test]
fn permission_shows_invisible_characters() {
    let text = permission_text("cat notes\u{202e}txt\u{200b}.sh");
    assert!(text.contains("⟨U+202E⟩") && text.contains("⟨U+200B⟩"), "{text}");
    assert!(!text.contains('\u{202e}') && !text.contains('\u{200b}'));
    check_message(&text);
}

#[test]
fn permission_is_valid_for_random_summaries() {
    let mut rng = Rng::new(3);
    for _ in 0..200 {
        let len = rng.below(9000);
        let summary = random_text(&mut rng, len);
        let text = permission_text(&summary);
        check_message(&text);
        assert!(text.chars().all(|c| !hidden_literal(c)), "{text:?}");
    }
}

fn hidden_literal(c: char) -> bool {
    c != '\n' && super::text::hidden(c, false) && !matches!(c, '⟨' | '⟩')
}

#[test]
fn question_numbers_options_and_marks_the_recommended() {
    let text = question("alpha", "Which way?", Some(&choices(&["left", "right"], 1, false)), &[0]);
    assert!(text.contains("1. left"), "{text}");
    assert!(text.contains("2. right <i>(recommended)</i>"), "{text}");
    check_message(&text);
}

#[test]
fn question_marks_every_chosen_option_when_many() {
    let text = question("alpha", "Pick", Some(&choices(&["a", "b", "c"], 0, true)), &[0, 2]);
    assert!(text.contains("1. ☑ a") && text.contains("2. ☐ b") && text.contains("3. ☑ c"), "{text}");
}

#[test]
fn question_clips_the_text_before_the_options() {
    let long: String = "word ".repeat(3000);
    let text = question("alpha", &long, Some(&choices(&["yes", "no"], 0, false)), &[]);
    check_message(&text);
    assert!(text.contains("1. yes"), "{text}");
    assert!(text.ends_with("2. no"), "{text}");
}

#[test]
fn question_without_options_is_valid_for_random_input() {
    let mut rng = Rng::new(4);
    for _ in 0..200 {
        let len = rng.below(6000);
        let pieces = rng.below(200);
        let body = random_markdown(&mut rng, pieces);
        let text = format!("{}{}", random_text(&mut rng, len), body);
        check_message(&question("who\u{202e}", &text, None, &[]));
        let options: Vec<String> =
            (0..rng.below(60)).map(|i| format!("option {i} {}", random_text(&mut rng, 40))).collect();
        let refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let many = rng.below(2) == 0;
        let chosen: Vec<usize> = (0..refs.len()).step_by(2).collect();
        let shown = if refs.len() < 2 { None } else { Some(choices(&refs, 1, many)) };
        check_message(&question("who", &text, shown.as_ref(), &chosen));
    }
}

#[test]
fn in_the_app_ends_by_saying_so() {
    let text = in_the_app("alpha", "**Approve** the `changes`");
    assert!(text.ends_with("Solve it in the app."), "{text}");
    assert!(text.contains("<b>Approve</b> the <code>changes</code>"), "{text}");
    check_message(&text);
}

#[test]
fn settled_fits_even_when_the_card_is_at_the_limit() {
    let card = format!("<pre>{}</pre>", "a".repeat(LIMIT));
    let text = settled(&card, "Approved from the app");
    check_message(&text);
    assert!(text.ends_with("Approved from the app</i>"), "{text}");
}

#[test]
fn inbox_is_one_or_two_plain_lines() {
    let text = inbox("proj", "alpha", "**Bold** `code` [link](https://x.y) text\nsecond\nthird");
    assert!(!text.contains("**") && !text.contains('`') && !text.contains("]("), "{text}");
    assert!(text.contains("<b>proj</b> · alpha"), "{text}");
    assert_eq!(text.lines().count(), 3, "{text}");
    check_message(&text);
}

#[test]
fn notice_takes_bold_and_code_only() {
    assert_eq!(
        notice("**proj** ran `cmd` and *not this*"),
        "<b>proj</b> ran <code>cmd</code> and *not this*"
    );
}

#[test]
fn every_card_is_valid_for_random_input() {
    let mut rng = Rng::new(5);
    for _ in 0..150 {
        let len = rng.below(5000);
        let text = random_text(&mut rng, len);
        let pieces = rng.below(100);
        let body = random_markdown(&mut rng, pieces);
        for message in turn("alpha\u{202e}", Some(&text), &body) {
            check_message(&message);
        }
        let card = permission_text(&text);
        check_message(&card);
        check_message(&settled(&card, &text));
        check_message(&in_the_app(&text, &body));
        check_message(&inbox(&text, &body, &text));
        check(&notice(&body)).unwrap();
    }
}

fn session(id: &str, name: &str, state: Activity) -> Session {
    Session {
        id: id.into(),
        project: 1,
        folder: 1,
        kind: SessionKind::Claude,
        name: Some(name.into()),
        title: None,
        cwd: PathBuf::from("/work"),
        status: SessionStatus::Running,
        claude_id: None,
        plan: None,
        usage: Default::default(),
        started_at: 0,
        ended_at: None,
        live: Live { state, ..Live::default() },
    }
}

fn snapshot(sessions: Vec<Session>) -> Snapshot {
    Snapshot {
        projects: vec![Project {
            id: 1,
            name: "better-code".into(),
            folders: vec![],
            config: ProjectConfig::default(),
            created_at: 0,
        }],
        sessions,
        ..Snapshot::default()
    }
}

#[test]
fn board_says_when_nothing_is_going_on() {
    let text = board(&snapshot(vec![]), 1, None, 0);
    assert!(text.starts_with("<b>better-code</b>"), "{text}");
    assert!(text.contains("Nothing is going on."), "{text}");
    check_message(&text);
}

#[test]
fn board_marks_the_active_session_and_is_stable() {
    let snap = snapshot(vec![
        session("k1", "alpha", Activity::Working),
        session("k2", "beta", Activity::Permission),
    ]);
    let active = "k2".to_owned();
    let first = board(&snap, 1, Some(&active), 1_000);
    let later = board(&snap, 1, Some(&active), 99_000);
    assert_eq!(first, later, "the same state gives the same text");
    assert!(first.contains("▸ 🟡 <b>beta</b> · Needs permission"), "{first}");
    assert!(first.contains("🟢 <b>alpha</b> · Working"), "{first}");
    check_message(&first);
}

#[test]
fn board_is_bounded() {
    let sessions: Vec<Session> =
        (0..20).map(|i| session(&format!("k{i}"), &format!("s{i}"), Activity::Idle)).collect();
    let text = board(&snapshot(sessions), 1, None, 0);
    assert!(text.contains("<i>and 12 more</i>"), "{text}");
    check_message(&text);
}

#[test]
fn board_of_a_missing_project_is_a_line() {
    let text = board(&snapshot(vec![]), 9, None, 0);
    check_message(&text);
}

#[test]
fn check_rejects_what_telegram_rejects() {
    assert!(check("<b>x</b></i>").is_err());
    assert!(check("<b><b>x</b></b>").is_err());
    assert!(check("<pre><b>x</b></pre>").is_err());
    assert!(check("<blockquote><blockquote>x</blockquote></blockquote>").is_err());
    assert!(check("a < b").is_err());
    assert!(check("<u>x</u>").is_err());
    assert!(check("<a href=\"javascript:x\">x</a>").is_err());
    assert!(check("<b>x</b>").is_ok());
    assert!(check("<pre><code class=\"language-rust\">x</code></pre>").is_ok());
}

#[test]
fn the_approval_card_shows_the_points_to_look_at_instead_of_the_summary() {
    let flow = |review: Option<&str>| -> bc_proto::Flow {
        serde_json::from_value(json!({
            "id": "k", "session": null, "project": 1, "task": null, "stage": "approval", "revision": 1,
            "since": 0, "summary": "The whole long summary", "review": review, "round": 0, "max_rounds": 2,
            "checks": [], "reason": null, "repos": [],
        }))
        .unwrap()
    };
    let with = work::approval("Title", &flow(Some("- Check the retry delay")));
    assert!(with.contains("Check the retry delay") && !with.contains("whole long summary"), "{with}");
    let without = work::approval("Title", &flow(None));
    assert!(without.contains("The whole long summary"), "{without}");
}
