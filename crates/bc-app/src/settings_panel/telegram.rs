//! Settings > Telegram: the remote control. It shows what the core has, and
//! sends what the user asks for. The token is only typed here: once the core
//! accepts it, it is not shown again.

use bc_proto::{Reply, Request, Secret, TelegramAction, TelegramPairing, TelegramState, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{config, row};
use crate::core::Core;
use crate::{dialogs, names};

const MINUTE: i64 = 60_000;

/// A code that the user asked for, and the account at that time: a code that
/// links another account is done once the account changes.
struct Pairing {
    pairing: TelegramPairing,
    user_before: Option<String>,
}

pub struct TelegramForm {
    core: Entity<Core>,
    /// The token that is being typed. It is cleared once the core accepts it.
    token: Entity<InputState>,
    pairing: Option<Pairing>,
    _subscriptions: Vec<Subscription>,
}

impl TelegramForm {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let token =
            cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Token from @BotFather"));
        let subscriptions = vec![
            cx.observe(&core, |this, _, cx| this.follow(cx)),
            cx.subscribe_in(&token, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self { core, token, pairing: None, _subscriptions: subscriptions }
    }

    /// Forgets a code when it has done its work, or when the remote control
    /// no longer waits for one.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let status = self.core.read(cx).snapshot.telegram.clone();
        if let Some(pairing) = &self.pairing {
            let waiting = match status.state {
                TelegramState::Unpaired => true,
                TelegramState::Ready => status.user == pairing.user_before,
                _ => false,
            };
            if !waiting {
                self.pairing = None;
            }
        }
        cx.notify();
    }

    /// Sends the token that was typed. The field is cleared only once the core
    /// has accepted it.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.token.read(cx).value().trim().to_owned();
        if token.is_empty() {
            return;
        }
        let token_input = self.token.clone();
        let request = action(TelegramAction::SetToken { token: Secret(token) });
        Core::perform(request, window, cx, move |_, window, cx| {
            token_input.update(cx, |input, cx| input.set_value("", window, cx));
        });
    }

    fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user_before = self.core.read(cx).snapshot.telegram.user.clone();
        let form = cx.entity().downgrade();
        Core::perform(action(TelegramAction::Pair), window, cx, move |reply, _, cx| {
            let Reply::TelegramPairing(pairing) = reply else { return };
            let _ = form.update(cx, |form, cx| {
                form.pairing = Some(Pairing { pairing, user_before });
                cx.notify();
            });
        });
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::confirm(
            "Disconnect Telegram?".into(),
            "Forgets the token, the linked account and the topics of the bot. What is in Telegram stays.",
            "Disconnect",
            action(TelegramAction::Remove),
            window,
            cx,
        );
    }

    fn token_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = self.token.read(cx).value().trim().is_empty();
        h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(
                Input::new(&self.token).id("telegram-token").aria_label("Token from BotFather").small(),
            ))
            .child(
                Button::new("telegram-connect")
                    .primary()
                    .small()
                    .label("Connect")
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
            )
    }

    fn pairing_block(
        &self,
        pairing: &Pairing,
        bot: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let left = pairing.pairing.until - now();
        let link = pairing.pairing.link.0.clone();
        let code = pairing.pairing.code.0.clone();
        let copy = code.clone();
        let box_ = v_flex()
            .id("telegram-pairing")
            .test_support()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .text_sm();
        if left <= 0 {
            return box_
                .child(div().child("The code has expired. Ask for a new one."))
                .child(
                    Button::new("telegram-new-code")
                        .outline()
                        .small()
                        .label("New code")
                        .on_click(cx.listener(|this, _, window, cx| this.pair(window, cx))),
                )
                .into_any_element();
        }
        let minutes = (left + MINUTE - 1) / MINUTE;
        let more = if minutes == 1 { "1 more minute".into() } else { format!("{minutes} more minutes") };
        let text = format!("Send this code to {bot} in Telegram. It works for {more}.");
        box_.child(names::stand_out(text, &[bot], cx))
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(
                        Button::new("telegram-open")
                            .primary()
                            .small()
                            .label("Open Telegram")
                            .on_click(move |_, _, cx| cx.open_url(&link)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().text_color(muted).child("or send the code yourself:"))
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(code)),
                    )
                    .child(Button::new("telegram-copy").outline().small().label("Copy code").on_click(
                        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())),
                    )),
            )
            .into_any_element()
    }
}

/// The request for an action of the user about the remote control.
fn action(action: TelegramAction) -> Request {
    Request::Telegram { origin: config::origin(), action }
}

/// The note that is in every state: what works from Telegram, and what does
/// not, with the risks in plain words.
fn note(cx: &App) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .gap_1()
        .text_xs()
        .text_color(muted)
        .child(div().child(
            "From Telegram you can answer the sessions that run, approve and commit their work, start or \
             retry plans, and stop or replace stalled agents. You cannot create sessions, projects or tasks, \
             change settings, or delete anything there.",
        ))
        .child(div().child("Messages go through Telegram's servers. They are not end-to-end encrypted."))
        .child(div().child(
            "Whoever gets into the Telegram account can use it. Turn on two-step verification in Telegram.",
        ))
        .child(div().child("The Mac has to be awake to answer. See Keep the Mac awake in General."))
}

/// The topics of the bot: without them Telegram does not send anything.
fn topics(cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .id("telegram-topics")
        .test_support()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().warning)
        .text_sm()
        .child(div().font_weight(FontWeight::SEMIBOLD).child("Turn on topics for the bot"))
        .child(names::stand_out(
            "In @BotFather, open your bot, go to Bot Settings, and turn on Threaded Mode. Once Telegram \
             accepts it, better-code goes on by itself.",
            &["@BotFather"],
            cx,
        ))
}

impl Render for TelegramForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.core.read(cx).snapshot.telegram.clone();
        let bot = status.bot.as_ref().map(|bot| format!("@{bot}")).unwrap_or_else(|| "the bot".into());
        let mut body = v_flex().w_full().gap_3().text_sm();
        if status.needs_topics && !matches!(status.state, TelegramState::Off) {
            body = body.child(topics(cx));
        }
        match &status.state {
            TelegramState::Off => {
                body = body
                    .child(div().child(
                        "From your phone you can go on with the sessions that run, and decide on the work, \
                         plans and agents that wait for you.",
                    ))
                    .child(names::stand_out(
                        "To get a token, open @BotFather in Telegram, send /newbot, and paste the token that \
                         it sends back here.",
                        &["@BotFather"],
                        cx,
                    ))
                    .child(self.token_row(cx));
            }
            TelegramState::Connecting => {
                body = body
                    .child(div().child("Connecting to Telegram. If the network is lost, it keeps trying."));
            }
            TelegramState::Failed { reason } => {
                let text = format!(
                    "Telegram said: {reason} To go on, paste the token of the bot again below, or make a \
                     new bot with /newbot in @BotFather."
                );
                body = body.child(div().child(text)).child(self.token_row(cx));
            }
            TelegramState::Unpaired => {
                let text = format!(
                    "Telegram accepted {bot}. To link your account, send it the code from the Telegram \
                     account that may control better-code. Only that account is obeyed."
                );
                body = body.child(names::stand_out(text, &[bot.as_str()], cx));
                body = body.children(self.pairing_or_start(&bot, cx));
            }
            TelegramState::Ready => {
                let user = status.user.clone().unwrap_or_default();
                let text = format!("Linked to {user} through {bot}.");
                body = body.child(names::stand_out(text, &[user.as_str(), bot.as_str()], cx));
                body = body.children(self.pairing.as_ref().map(|p| self.pairing_block(p, &bot, cx)));
            }
        }
        // Whatever its state, a bot that was set up can be taken away.
        if status.state != TelegramState::Off {
            let another = (status.state == TelegramState::Ready).then(|| {
                Button::new("telegram-link-another")
                    .outline()
                    .small()
                    .label("Link another account")
                    .on_click(cx.listener(|this, _, window, cx| this.pair(window, cx)))
            });
            let disconnect = Button::new("telegram-disconnect")
                .ghost()
                .small()
                .label("Disconnect")
                .on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx)));
            body = body.child(h_flex().gap_2().children(another).child(disconnect));
        }
        body.child(note(cx)).into_any_element()
    }
}

impl TelegramForm {
    /// The start of linking: a button for a code, or the code itself.
    fn pairing_or_start(&self, bot: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        match &self.pairing {
            Some(pairing) => Some(self.pairing_block(pairing, bot, cx).into_any_element()),
            // In a row, so that the button keeps its own width.
            None => Some(
                h_flex()
                    .child(
                        Button::new("telegram-pair")
                            .primary()
                            .small()
                            .label("Link your account")
                            .on_click(cx.listener(|this, _, window, cx| this.pair(window, cx))),
                    )
                    .into_any_element(),
            ),
        }
    }
}

/// The page: the form is one item, because what it shows depends on the core.
pub fn page(form: Entity<TelegramForm>) -> SettingPage {
    let item = row("Remote control", move |_, _| form.clone()).layout(gpui_kit::Axis::Vertical);
    SettingPage::new("Telegram").icon(IconName::Bot).group(SettingGroup::new().item(item))
}
