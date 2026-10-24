//! The AI Assist panel: a conversation with the provider chosen in Options,
//! which acts in WDS through `ai_tools`, asking before it changes anything
//! or sends rows away.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    InputEvent, InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton, Textarea,
    TextareaState,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Disableable, FocusableExt, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_ai::{Call, Chat, Event, Provider, Reply, Stop};

use crate::ai_tools;
use crate::data_compare::Services;
use crate::icons::AppIcon;
use crate::options::{self, AI_PROVIDER, Options};

/// Calls a question may take before the assistant is stopped.
const MOST_ROUNDS: usize = 40;

const SYSTEM: &str = include_str!("ai_system.md");

/// What the panel shows, in order.
enum Entry {
    User(String),
    Assistant(String),
    Tool {
        label: String,
        state: Step,
    },
    Ask {
        question: String,
        detail: Option<String>,
        answered: Option<bool>,
    },
    Note {
        text: String,
        error: bool,
    },
}

#[derive(Clone, PartialEq)]
enum Step {
    Running,
    Done,
    Failed(String),
}

enum Msg {
    Event(Event),
    Done(Result<Reply, wds_ai::Error>),
}

/// A provider is chosen in Settings; until then the panel and its tab hide.
pub fn enabled(cx: &App) -> bool {
    let provider = cx.global::<Options>().text(AI_PROVIDER);
    Provider::ALL.into_iter().any(|p| p.label() == provider)
}

/// The provider in Settings, its model and its key.
fn configured(cx: &App) -> Result<(Provider, String, String), String> {
    let options = cx.global::<Options>();
    let provider = options.text(AI_PROVIDER);
    let provider = Provider::ALL
        .into_iter()
        .find(|p| p.label() == provider)
        .ok_or_else(|| "Choose a provider in Settings › General › AI Assistant.".to_owned())?;
    let (key, model) = match provider {
        Provider::Claude => ("ai.claude.key", "ai.claude.model"),
        Provider::OpenAi => ("ai.openai.key", "ai.openai.model"),
    };
    let key = options.secret(key).ok_or_else(|| {
        format!(
            "Enter the {} API key in Settings › General › AI Assistant.",
            provider.label()
        )
    })?;
    let model = match options.text(model).trim() {
        "" => provider.default_model().to_owned(),
        model => model.to_owned(),
    };
    Ok((provider, model, key))
}

pub struct AiPanel {
    services: Services,
    chat: Option<Chat>,
    entries: Vec<Entry>,
    input: Entity<TextareaState>,
    /// Set while the model answers; setting it stops the answer.
    cancel: Option<Arc<AtomicBool>>,
    /// Running the calls of an answer.
    calling: bool,
    /// Stop was pressed while the calls ran.
    stopped: bool,
    /// The question waiting for Allow or Deny.
    answer: Option<oneshot::Sender<bool>>,
    rounds: usize,
    /// Counts the requests sent; what a stopped one still sends is dropped.
    turns: usize,
    scroll: ScrollHandle,
    _input: Subscription,
}

impl AiPanel {
    pub fn new(services: Services, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true)
                .placeholder("Ask about your servers, or ask for something to be done")
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                // Send follows whether there is text.
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        Self {
            services,
            chat: None,
            entries: Vec::new(),
            input,
            cancel: None,
            calling: false,
            stopped: false,
            answer: None,
            rounds: 0,
            turns: 0,
            scroll: ScrollHandle::new(),
            _input: subscription,
        }
    }

    fn busy(&self) -> bool {
        self.cancel.is_some() || self.calling
    }

    fn note(&mut self, text: impl Into<String>, error: bool) {
        self.entries.push(Entry::Note {
            text: text.into(),
            error,
        });
    }

    fn new_conversation(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.chat = None;
        self.entries.clear();
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() || self.busy() {
            return;
        }
        let (provider, model, _) = match configured(cx) {
            Ok(configured) => configured,
            Err(err) => {
                self.note(err, true);
                cx.notify();
                return;
            }
        };
        let same = self
            .chat
            .as_ref()
            .is_some_and(|chat| chat.provider() == provider && chat.model() == model);
        if !same {
            if self.chat.is_some() {
                self.note(format!("A new conversation with {model}."), false);
            }
            self.chat = Some(Chat::new(provider, model, SYSTEM, ai_tools::tools()));
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let context = self.context(cx);
        if let Some(chat) = &mut self.chat {
            chat.ask(&format!("{context}\n\n{text}"));
        }
        self.entries.push(Entry::User(text));
        self.rounds = 0;
        self.turn(window, cx);
    }

    /// What the user has open, for the model to take "this" from.
    fn context(&self, cx: &App) -> String {
        let mut lines = Vec::new();
        if let Some(home) = dirs::home_dir() {
            lines.push(format!("Home folder: {}", home.display()));
        }
        lines.push(crate::shortcuts::summary(cx));
        if let Some(workspace) = self.services.workspace.upgrade() {
            lines.extend(workspace.read(cx).ai_context(cx));
        }
        format!("<wds_context>\n{}\n</wds_context>", lines.join("\n"))
    }

    /// Sends the conversation and streams the answer in.
    fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(chat), Ok((_, _, key))) = (&self.chat, configured(cx)) else {
            return;
        };
        let request = chat.request(&key);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.turns += 1;
        let turn = self.turns;
        self.entries.push(Entry::Assistant(String::new()));
        let (sent, mut received) = mpsc::unbounded();
        std::thread::spawn(move || {
            let events = sent.clone();
            let done = wds_ai::send(&request, &cancel, &mut |event| {
                let _ = events.unbounded_send(Msg::Event(event));
            });
            let _ = sent.unbounded_send(Msg::Done(done));
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(msg) = received.next().await {
                let current = this.update_in(cx, |this, window, cx| {
                    let current = this.turns == turn;
                    if current {
                        this.received(msg, window, cx);
                    }
                    current
                });
                if !current.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        self.scroll_down(cx);
    }

    fn received(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match msg {
            Msg::Event(Event::Text(more)) => {
                if let Some(Entry::Assistant(text)) = self.entries.last_mut() {
                    text.push_str(&more);
                }
            }
            Msg::Event(Event::Calling(_)) => {}
            Msg::Done(done) => {
                self.cancel = None;
                if matches!(self.entries.last(), Some(Entry::Assistant(text)) if text.trim().is_empty())
                {
                    self.entries.pop();
                }
                let Some(chat) = &mut self.chat else {
                    return;
                };
                match done {
                    Ok(reply) => match reply.stop {
                        Stop::Refused => {
                            chat.retract();
                            self.note("The model declined to answer this.", true);
                        }
                        Stop::Limit => {
                            chat.take(&reply);
                            self.note("The answer was cut off at its length limit.", true);
                        }
                        Stop::Done => chat.take(&reply),
                        Stop::Tools => {
                            chat.take(&reply);
                            self.call(reply.calls, window, cx);
                        }
                    },
                    Err(err) => {
                        chat.retract();
                        self.note(err.to_string(), true);
                    }
                }
            }
        }
        self.scroll_down(cx);
        cx.notify();
    }

    /// Runs the calls one by one, asking first where they ask, then sends
    /// back what came of them.
    fn call(&mut self, calls: Vec<Call>, window: &mut Window, cx: &mut Context<Self>) {
        self.rounds += 1;
        if self.rounds > MOST_ROUNDS {
            if let Some(chat) = &mut self.chat {
                chat.retract();
            }
            self.note("Stopped after too many steps.", true);
            return;
        }
        self.calling = true;
        self.stopped = false;
        let services = self.services.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut results = Vec::new();
            for call in calls {
                let stopped = this.read_with(cx, |this, _| this.stopped).unwrap_or(true);
                let input = match (stopped, call.input) {
                    (true, _) => {
                        results.push((call.id, Err("Stopped by the user.".to_owned())));
                        continue;
                    }
                    (false, Err(err)) => {
                        results.push((call.id, Err(err)));
                        continue;
                    }
                    (false, Ok(input)) => input,
                };
                let shown = ai_tools::shown(&call.name, &input);
                if let Some(question) = shown.ask {
                    let (sent, answer) = oneshot::channel();
                    let asked = this.update(cx, |this, cx| {
                        this.entries.push(Entry::Ask {
                            question,
                            detail: shown.detail,
                            answered: None,
                        });
                        this.answer = Some(sent);
                        this.scroll_down(cx);
                        cx.notify();
                    });
                    if asked.is_err() {
                        return;
                    }
                    if !answer.await.unwrap_or(false) {
                        let why = "The user declined this; ask before trying it another way.";
                        results.push((call.id, Err(why.to_owned())));
                        continue;
                    }
                }
                let _ = this.update(cx, |this, cx| {
                    this.entries.push(Entry::Tool {
                        label: shown.label,
                        state: Step::Running,
                    });
                    this.scroll_down(cx);
                    cx.notify();
                });
                let result = ai_tools::run(&call.name, input, services.clone(), cx).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(Entry::Tool { state, .. }) = this.entries.last_mut() {
                        *state = match &result {
                            Ok(_) => Step::Done,
                            Err(err) => Step::Failed(err.clone()),
                        };
                    }
                    cx.notify();
                });
                results.push((call.id, result));
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.calling = false;
                let Some(chat) = &mut this.chat else {
                    return;
                };
                if this.stopped {
                    chat.retract();
                    this.note("Stopped.", false);
                    cx.notify();
                } else {
                    chat.answer(&results);
                    this.turn(window, cx);
                }
            });
        })
        .detach();
    }

    /// Stops at once: a request still waiting for the server is left to
    /// end on its own.
    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
            self.turns += 1;
            if matches!(self.entries.last(), Some(Entry::Assistant(text)) if text.trim().is_empty())
            {
                self.entries.pop();
            }
            if let Some(chat) = &mut self.chat {
                chat.retract();
            }
            self.note("Stopped.", false);
            cx.notify();
        }
        self.stopped = self.calling;
        self.reply(false, cx);
    }

    fn reply(&mut self, yes: bool, cx: &mut Context<Self>) {
        if let Some(sent) = self.answer.take() {
            let _ = sent.send(yes);
            for entry in self.entries.iter_mut().rev() {
                if let Entry::Ask { answered, .. } = entry {
                    *answered = Some(yes);
                    break;
                }
            }
            cx.notify();
        }
    }

    fn scroll_down(&self, _: &mut Context<Self>) {
        self.scroll.scroll_to_bottom();
    }

    fn render_entry(&self, ix: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match entry {
            Entry::User(text) => div()
                .px_3()
                .py_2()
                .rounded(theme.radius)
                .bg(theme.muted)
                .text_sm()
                .child(text.clone())
                .into_any_element(),
            Entry::Assistant(text) if text.is_empty() => h_flex()
                .gap_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(Spinner::new().small())
                .child("Thinking…")
                .into_any_element(),
            Entry::Assistant(text) => TextView::markdown(("ai-answer", ix), text.clone())
                .selectable(true)
                .text_sm()
                .into_any_element(),
            Entry::Tool { label, state } => {
                let (icon, color) = match state {
                    Step::Running => (None, theme.muted_foreground),
                    Step::Done => (Some(AppIcon::Check), theme.muted_foreground),
                    Step::Failed(_) => (Some(AppIcon::X), theme.danger),
                };
                v_flex()
                    .gap_1()
                    .text_sm()
                    .text_color(color)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(match icon {
                                Some(icon) => Icon::new(icon).small().into_any_element(),
                                None => Spinner::new().small().into_any_element(),
                            })
                            .child(label.clone()),
                    )
                    .when_some(
                        match state {
                            Step::Failed(err) => Some(err.clone()),
                            _ => None,
                        },
                        |el, err| el.child(div().pl_6().child(err)),
                    )
                    .into_any_element()
            }
            Entry::Ask {
                question,
                detail,
                answered,
            } => {
                let open = answered.is_none() && self.answer.is_some();
                v_flex()
                    .gap_2()
                    .p_2()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .text_sm()
                    .child(question.clone())
                    .when_some(detail.clone(), |el, detail| {
                        el.child(
                            div()
                                .id(("ai-detail", ix))
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded(theme.radius)
                                .bg(theme.muted)
                                .font_family(theme.mono_font_family.clone())
                                .text_xs()
                                .child(detail),
                        )
                    })
                    .child(match answered {
                        Some(true) => div()
                            .text_color(theme.muted_foreground)
                            .child("Allowed")
                            .into_any_element(),
                        Some(false) => div()
                            .text_color(theme.muted_foreground)
                            .child("Declined")
                            .into_any_element(),
                        None => h_flex()
                            .gap_2()
                            .child(
                                Button::new(("ai-allow", ix))
                                    .primary()
                                    .small()
                                    .label("Allow")
                                    .disabled(!open)
                                    .on_click(cx.listener(|this, _, _, cx| this.reply(true, cx))),
                            )
                            .child(
                                Button::new(("ai-deny", ix))
                                    .outline()
                                    .small()
                                    .label("Deny")
                                    .disabled(!open)
                                    .on_click(cx.listener(|this, _, _, cx| this.reply(false, cx))),
                            )
                            .into_any_element(),
                    })
                    .into_any_element()
            }
            Entry::Note { text, error } => div()
                .text_sm()
                .text_color(match error {
                    true => theme.danger,
                    false => theme.muted_foreground,
                })
                .child(text.clone())
                .into_any_element(),
        }
    }
}

impl Render for AiPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let has_text = !self.input.read(cx).value().trim().is_empty();
        let configured = configured(cx);
        let model = match &configured {
            Ok((_, model, _)) => model.clone(),
            Err(_) => "Not set up".into(),
        };
        let entries: Vec<AnyElement> = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| self.render_entry(ix, entry, cx))
            .collect();
        let empty = entries.is_empty();
        let theme = cx.theme();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().min_w_0().truncate().child(model))
                    .child(
                        Button::new("ai-new")
                            .ghost()
                            .small()
                            .icon(AppIcon::Plus)
                            .tooltip("New Conversation")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.new_conversation(cx))),
                    )
                    .child(
                        Button::new("ai-settings")
                            .ghost()
                            .small()
                            .icon(AppIcon::Settings)
                            .tooltip("AI Assistant Settings")
                            .on_click(|_, window, cx| {
                                crate::options_dialog::open(options::AI_ASSISTANT, window, cx)
                            }),
                    ),
            )
            .child(
                div()
                    .id("ai-entries")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        v_flex()
                            .p_3()
                            .gap_3()
                            .when(empty, |el| {
                                el.child(
                                    div().text_sm().text_color(theme.muted_foreground).child(
                                        match &configured {
                                            Ok(_) => "Ask about your servers and databases, \
                                                      or for scripts, queries, masking rules \
                                                      and files. Anything that changes a \
                                                      database or a file, or sends rows to \
                                                      the AI provider, asks you first."
                                                .to_owned(),
                                            Err(err) => err.clone(),
                                        },
                                    ),
                                )
                            })
                            .children(entries),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        // The panel's full width, without a frame of its own.
                        InputGroup::new("ai-input")
                            .rounded_none()
                            .border_0()
                            .focus_ring(false)
                            .input(Textarea::new(&self.input))
                            .addon(
                                InputGroupAddon::new("ai-actions")
                                    .align(InputGroupAddonAlignment::BlockEnd)
                                    .justify_end()
                                    .child(match busy {
                                        true => InputGroupButton::new("ai-stop")
                                            .icon(AppIcon::PlayerStop)
                                            .tooltip("Stop")
                                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                                        false => InputGroupButton::new("ai-send")
                                            .icon(AppIcon::Send)
                                            .tooltip("Send")
                                            .disabled(configured.is_err() || !has_text)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.send(window, cx)
                                            })),
                                    }),
                            ),
                    ),
            )
    }
}
