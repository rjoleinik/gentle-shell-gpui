//! The small sheet the ＋ of a machine's bots opens: a name, a folder picked
//! with the explorer or from those already used there, and what the bot is
//! for. Every field takes the keyboard on its own: Tab and Shift-Tab move
//! between them, Esc closes, ⌘↵ (Ctrl+↵) creates.

use gentle_core::list_nav;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    IndentInline, Input, InputEvent, InputState, OutdentInline, Textarea, TextareaState,
};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pi_rpc::remote::relay::BotSpec;

use crate::features::remote::{self, BotCreateError};
use crate::shared::{button::ActionButton, language, ui};

/// The sheet's width, in px at 100 %.
pub(crate) const SHEET_WIDTH: f32 = 336.;

pub(crate) enum NewBotEvent {
    /// Pick the folder with the explorer, from the one chosen so far.
    Browse(Option<String>),
    /// The bot was created: its id.
    Created(String),
    Close,
}

impl EventEmitter<NewBotEvent> for NewBotSheet {}

pub(crate) struct NewBotSheet {
    target: String,
    /// The machine, as the sheet names it.
    place: String,
    name: Entity<InputState>,
    folder: Option<String>,
    recent: Vec<String>,
    instructions: Entity<TextareaState>,
    folder_focus: FocusHandle,
    recent_focus: Vec<FocusHandle>,
    create_focus: FocusHandle,
    saving: bool,
    error: Option<BotCreateError>,
    _subscriptions: Vec<Subscription>,
}

impl NewBotSheet {
    /// On the machine whose key is `target`, called `place`, starting on
    /// `folder` when one is known, offering `recent` (at most
    /// [`super::RECENT_FOLDERS`]); the name takes the keyboard.
    pub(crate) fn new(
        target: String,
        place: String,
        folder: Option<String>,
        mut recent: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        recent.truncate(super::RECENT_FOLDERS);
        let name = cx.new(|cx| InputState::new(window, cx));
        name.update(cx, |input, cx| input.focus(window, cx));
        let instructions = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder(language::text(cx, "bots.new.instructions_placeholder"))
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &name,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.step(true, window, cx),
                    _ => {}
                },
            ),
            cx.subscribe(&instructions, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
        ];
        Self {
            recent_focus: recent.iter().map(|_| cx.focus_handle()).collect(),
            target,
            place,
            name,
            folder,
            recent,
            instructions,
            folder_focus: cx.focus_handle(),
            create_focus: cx.focus_handle(),
            saving: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    /// The folder the explorer picked: chosen, and the keyboard moves on to
    /// what the bot is for.
    pub(crate) fn set_folder(
        &mut self,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.folder = Some(folder);
        self.instructions
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Every place that takes the keyboard, in Tab's order.
    fn stops(&self, cx: &App) -> Vec<FocusHandle> {
        let mut stops = vec![
            self.name.read(cx).focus_handle(cx),
            self.folder_focus.clone(),
        ];
        stops.extend(self.recent_focus.iter().cloned());
        stops.push(self.instructions.read(cx).focus_handle(cx));
        stops.push(self.create_focus.clone());
        stops
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops(cx);
        let at = stops
            .iter()
            .position(|stop| stop.contains_focused(window, cx))
            .unwrap_or(0);
        let next = list_nav::cycle(at, stops.len(), forward);
        if next == 0 {
            self.name.update(cx, |input, cx| input.focus(window, cx));
        } else if next == stops.len() - 2 {
            self.instructions
                .update(cx, |input, cx| input.focus(window, cx));
        } else {
            stops[next].focus(window, cx);
        }
        cx.notify();
    }

    fn unconfirmed(&self) -> bool {
        matches!(self.error, Some(BotCreateError::Unconfirmed))
    }

    fn ready(&self, cx: &App) -> bool {
        !self.saving
            && !self.unconfirmed()
            && self.folder.is_some()
            && !self.name.read(cx).value().trim().is_empty()
            && super::machine(&self.target, cx)
                .is_some_and(|m| m.bots_online() && m.bots.listed.is_some())
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let spec = BotSpec {
            name: self.name.read(cx).value().to_string(),
            cwd: self.folder.clone().unwrap_or_default(),
            instructions: self.instructions.read(cx).value().to_string(),
        };
        match remote::create_bot(&self.target, &spec, cx) {
            Err(error) => self.error = Some(error),
            Ok(reply) => {
                self.error = None;
                self.saving = true;
                cx.spawn(async move |sheet, cx| {
                    let outcome = reply
                        .recv()
                        .await
                        .unwrap_or(Err(BotCreateError::Unconfirmed));
                    // A sheet closed meanwhile is gone: nothing to tell.
                    let _ = sheet.update(cx, |this, cx| {
                        this.saving = false;
                        match outcome {
                            Ok(id) => cx.emit(NewBotEvent::Created(id)),
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        // Whether it was created isn't known: read the list again before
        // another try.
        if self.unconfirmed() {
            remote::refresh_bots(&self.target, cx);
        }
        cx.emit(NewBotEvent::Close);
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        cx.emit(NewBotEvent::Browse(self.folder.clone()));
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let secondary = if cfg!(target_os = "macos") {
            keystroke.modifiers.platform
        } else {
            keystroke.modifiers.control
        };
        let press = matches!(keystroke.key.as_str(), "enter" | "space");
        match keystroke.key.as_str() {
            "escape" => self.close(cx),
            "tab" => self.step(!keystroke.modifiers.shift, window, cx),
            "enter" if secondary => self.create(cx),
            _ if press && self.folder_focus.is_focused(window) => self.browse(cx),
            _ if press && self.create_focus.is_focused(window) => self.create(cx),
            _ if press => {
                let Some(at) = self
                    .recent_focus
                    .iter()
                    .position(|focus| focus.is_focused(window))
                else {
                    return;
                };
                let folder = self.recent[at].clone();
                self.set_folder(folder, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// A field's caption.
fn caption(text: String) -> Div {
    div().pt_1().text_xs().text_color(ui::muted()).child(text)
}

impl Render for NewBotSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.ready(cx);
        let unconfirmed = self.unconfirmed();
        let place = self.place.clone();
        let folder: SharedString = self
            .folder
            .clone()
            .unwrap_or_else(|| language::text(cx, "bots.new.no_folder"))
            .into();
        let folder_tip = folder.clone();
        let chosen = self.folder.is_some();
        let mut recent = v_flex().gap_px();
        if !self.recent.is_empty() {
            recent = recent.child(
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(cx, "bots.new.recent").replace("{}", &place)),
            );
        }
        for (i, path) in self.recent.iter().enumerate() {
            let picked = self.folder.as_deref() == Some(path.as_str());
            let (path, tip) = (path.clone(), SharedString::from(path.clone()));
            recent =
                recent.child(
                    ui::picker_row(
                        ("new-bot-recent", i),
                        false,
                        picked,
                        Some(IconName::Folder),
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .child(path.clone()),
                    )
                    .debug_selector(move || format!("new-bot-recent-{i}"))
                    .track_focus(&self.recent_focus[i])
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(|s| s.border_color(ui::petal()))
                    .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_folder(path.clone(), window, cx)
                    })),
                );
        }
        let error = self.error.as_ref().map(|error| {
            let message = match error {
                BotCreateError::Unavailable => language::text(cx, "bots.unavailable"),
                BotCreateError::Busy => language::text(cx, "bots.busy"),
                BotCreateError::NotSent => language::text(cx, "bots.not_sent"),
                BotCreateError::Rejected(why) => {
                    language::text(cx, "bots.create_failed").replace("{}", why)
                }
                BotCreateError::Unconfirmed => language::text(cx, "bots.unconfirmed"),
            };
            div()
                .text_xs()
                .text_color(ui::warning())
                .whitespace_normal()
                .debug_selector(move || {
                    if unconfirmed {
                        "new-bot-unconfirmed"
                    } else {
                        "new-bot-error"
                    }
                    .into()
                })
                .child(message)
        });
        let create = (!unconfirmed).then(|| {
            div()
                .flex_none()
                .track_focus(&self.create_focus)
                .rounded_lg()
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|s| s.border_color(ui::petal()))
                .child(
                    ActionButton::new("new-bot-create")
                        .primary()
                        .small()
                        .min_w_0()
                        .flex_shrink(1.)
                        .label(language::text(cx, "bots.create"))
                        .loading(self.saving)
                        .disabled(!ready)
                        .debug_selector(|| "new-bot-create".into())
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                )
        });
        let sheet = ui::island(cx)
            .debug_selector(|| "new-bot-sheet".into())
            .occlude()
            .w(rems(SHEET_WIDTH / 16.))
            .max_w(window.viewport_size().width - px(16.))
            .p_3()
            .gap_1()
            .text_size(rems(13. / 16.))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                this.step(true, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &OutdentInline, window, cx| {
                this.step(false, window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(NewBotEvent::Close)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(language::text(cx, "bots.new.title").replace("{}", &place)),
            )
            .child(caption(language::text(cx, "bots.name")))
            .child(
                ui::field()
                    .debug_selector(|| "new-bot-name".into())
                    .child(Input::new(&self.name).appearance(false).small()),
            )
            .child(caption(
                language::text(cx, "bots.new.folder").replace("{}", &place),
            ))
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        div()
                            .id("new-bot-folder")
                            .debug_selector(|| "new-bot-folder".into())
                            .track_focus(&self.folder_focus)
                            .flex_1()
                            .min_w_0()
                            .h(rems(30. / 16.))
                            .flex()
                            .items_center()
                            .px_2()
                            .rounded_lg()
                            .bg(ui::well())
                            .border_1()
                            .border_color(ui::input())
                            .focus_visible(|s| s.border_color(ui::petal()))
                            .cursor_pointer()
                            .tooltip(move |window, cx| {
                                ui::tooltip(folder_tip.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.browse(cx)))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis_start()
                                    .font_family(ui::mono())
                                    .text_size(ui::code_rems(12.))
                                    .text_color(if chosen { ui::fg() } else { ui::faint() })
                                    .child(folder),
                            ),
                    )
                    .child(
                        ActionButton::new("new-bot-browse")
                            .secondary()
                            .small()
                            .flex_none()
                            .label(language::text(cx, "bots.new.browse"))
                            .debug_selector(|| "new-bot-browse".into())
                            .on_click(cx.listener(|this, _, _, cx| this.browse(cx))),
                    ),
            )
            .child(recent)
            .child(caption(language::text(cx, "bots.new.instructions")))
            .child(
                div()
                    .rounded_lg()
                    .bg(ui::well())
                    .border_1()
                    .border_color(ui::input())
                    .debug_selector(|| "new-bot-instructions".into())
                    .child(Textarea::new(&self.instructions).appearance(false)),
            )
            .children(error)
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .child(
                        ActionButton::new("new-bot-cancel")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(language::text(cx, "bots.new.cancel"))
                            .debug_selector(|| "new-bot-cancel".into())
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(div().flex_1())
                    .children(create),
            );
        if cx.reduce_motion() {
            sheet.into_any_element()
        } else {
            ui::popover_in("new-bot-in", sheet).into_any_element()
        }
    }
}
