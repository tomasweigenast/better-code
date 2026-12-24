//! The usage tab: the total, what has no data, and the estimates note.

use gpui_kit::TestAppContext;

use super::*;
use crate::fakes::Ledger;

impl Ui<'_> {
    /// Opens the usage tab, and forgets the request that it made.
    fn show_usage(&mut self) {
        let workspace = self.workspace.clone();
        self.act(|window, cx| workspace.update(cx, |w, cx| w.show_usage(window, cx)));
        self.link.asked();
    }
}

#[gpui_kit::test]
async fn usage_counts_the_runs_without_data_next_to_the_cost(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    *link.ledger.lock() = Ledger::sample(bc_proto::now());
    let mut ui = Ui::new(cx, link).await;
    ui.show_usage();
    assert!(ui.sees("usage-cost"), "the total is shown");
    assert!(ui.sees("usage-no-data"), "the runs that said nothing are counted, not made $0");
}
