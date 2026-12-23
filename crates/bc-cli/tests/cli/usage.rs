use bc_proto::{Reply, Request, Tokens, Usage, UsageReport, UsageRow, Usd, now};
use serde_json::{Value, json};

use crate::fake::Core;

fn core() -> Core {
    Core::answering(|request| {
        let Request::Usage { .. } = request else { return None };
        let tokens = Tokens { input: 12_345, output: 900, cache_read: 2_000_000, cache_write: 500_000 };
        let known = Usage { cost: Usd::from_dollars(1.234), tokens: Some(tokens), unknown: 0 };
        let silent = Usage { unknown: 2, ..Usage::default() };
        let row = |label: &str, usage| UsageRow { key: Some(label.into()), label: label.into(), usage };
        let rows = vec![row("2026-12-23", known), row("2026-12-22", silent)];
        Some(Reply::Usage(UsageReport { rows, total: known + silent }))
    })
}

#[test]
fn what_nobody_said_is_not_free() {
    let shown = "\
DAY         COST (EST.)  INPUT  OUTPUT  CACHE
2026-12-23  $1.23        12.3k  900     2.5M
2026-12-22  no data                            2 runs without data
total       $1.23        12.3k  900     2.5M   2 runs without data
";
    assert_eq!(core().ok(&["usage"]), shown);
    let json: Value = serde_json::from_str(&core().ok(&["usage", "--json"])).unwrap();
    assert_eq!((&json["total"]["cost"], &json["rows"][1]["usage"]["cost"]), (&json!(1.234), &Value::Null));
}

#[test]
fn asks_for_a_part_of_it() {
    let core = core();
    core.ok(&["usage", "--by", "stage", "-p", "shop", "--plan", "m9", "--since", "7d"]);
    let sent = core.requests().pop().unwrap();
    assert_eq!(
        (&sent["by"], &sent["filter"]["project"], &sent["filter"]["plan"]),
        (&json!("stage"), &json!(1), &json!("m9"))
    );
    let ago = now() - sent["filter"]["since"].as_i64().unwrap();
    assert!((7 * 86_400_000..7 * 86_400_000 + 60_000).contains(&ago), "{ago}");
    assert_eq!(core.bc(&["usage", "--since", "xd"]).status.code(), Some(2));
    assert_eq!(Core::new().ok(&["usage"]), "nothing was used\n");
}
