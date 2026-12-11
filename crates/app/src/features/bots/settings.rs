//! A bot's settings, in a small sheet below its row: its folder and what it
//! is for, as its server keeps them (there is no editing a bot), and its
//! scheduled work (`daily.rs`), which can be saved or turned off here. Where
//! its server can delete a bot, "Delete bot…" asks the sidebar to confirm.

use gentle_core::list_nav;
use gpui_kit::component::input::{IndentInline, OutdentInline, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::new_bot::SHEET_WIDTH;
use crate::shared::{button::ActionButton, language, ui, ui::ScrollArea as _};

pub(crate) enum BotSheetEvent {
    Close,
    /// The owner chose "Delete bot…"; the sidebar confirms it.
    Delete,
}

impl EventEmitter<BotSheetEvent> for BotSheet {}

pub(crate) struct BotSheet {
    pub(super) target: String,
    pub(super) bot: String,
    /// The machine, as the sheet names it.
    pub(super) place: String,
    /// The daily work's editor, and the rule text it was filled with.
    pub(super) editor: Option<(Option<String>, Entity<TextareaState>)>,
    /// Its time and weekdays, where the machine takes them.
    pub(super) schedule: Option<super::daily::Schedule>,
    /// Each weekday toggle's, Monday first.
    pub(super) day_focus: Vec<FocusHandle>,
    pub(super) send_error: Option<&'static str>,
    pub(super) save_focus: FocusHandle,
    pub(super) off_focus: FocusHandle,
    delete_focus: FocusHandle,
    pub(super) close_focus: FocusHandle,
    pub(super) _subscription: Option<Subscription>,
}

impl BotSheet {
    /// Bot `bot` of the machine whose key is `target`, called `place`. Its
    /// daily work is read again, unless a read or change is on its way.
    pub(crate) fn new(target: String, bot: String, place: String, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            target,
            bot,
            place,
            editor: None,
            schedule: None,
            day_focus: (0..7).map(|_| cx.focus_handle()).collect(),
            send_error: None,
            save_focus: cx.focus_handle(),
            off_focus: cx.focus_handle(),
            delete_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            _subscription: None,
        };
        if super::machine(&this.target, cx).is_some_and(|m| {
            m.daily_online() && m.bot_daily(&this.bot).is_none_or(|d| !d.is_pending())
        }) {
            this.request(None, cx);
        }
        this
    }

    pub(crate) fn key(&self) -> (&str, &str) {
        (&self.target, &self.bot)
    }

    /// What takes the keyboard as it opens: its Close, until the daily
    /// work's editor shows.
    pub(crate) fn first_focus(&self) -> FocusHandle {
        self.close_focus.clone()
    }

    /// Whether the bot can be deleted here: its server says so, and it is listed.
    fn can_delete(&self, cx: &App) -> bool {
        super::machine(&self.target, cx).is_some_and(|m| {
            m.delete_online()
                && m.bots
                    .listed
                    .as_ref()
                    .is_some_and(|bots| bots.iter().any(|bot| bot.id == self.bot))
        })
    }

    /// The places that take the keyboard, in Tab's order.
    fn stops(&self, cx: &App) -> Vec<FocusHandle> {
        let mut stops = Vec::new();
        if let Some((_, editor)) = &self.editor {
            stops.push(editor.read(cx).focus_handle(cx));
            if let Some(schedule) = self.schedule.as_ref().filter(|_| self.clock(cx).is_some()) {
                stops.push(schedule.time.read(cx).focus_handle(cx));
                stops.extend(self.day_focus.iter().cloned());
            }
            if self.daily_text(cx).is_some() {
                stops.push(self.off_focus.clone());
            }
            stops.push(self.save_focus.clone());
        }
        if self.can_delete(cx) {
            stops.push(self.delete_focus.clone());
        }
        stops.push(self.close_focus.clone());
        stops
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops(cx);
        let at = stops
            .iter()
            .position(|stop| stop.contains_focused(window, cx))
            .unwrap_or(stops.len() - 1);
        let next = list_nav::cycle(at, stops.len(), forward);
        let time = self.schedule.as_ref().map(|s| s.time.clone());
        match &self.editor {
            Some((_, editor)) if next == 0 => {
                editor.update(cx, |input, cx| input.focus(window, cx))
            }
            Some(_) if next == 1 && time.is_some() && self.clock(cx).is_some() => time
                .unwrap()
                .update(cx, |input, cx| input.focus(window, cx)),
            _ => stops[next].focus(window, cx),
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let secondary = if cfg!(target_os = "macos") {
            keystroke.modifiers.platform
        } else {
            keystroke.modifiers.control
        };
        let press = matches!(keystroke.key.as_str(), "enter" | "space");
        let day = (self.day_focus.iter())
            .position(|f| f.is_focused(window))
            .map(|at| super::daily::WEEK[at]);
        match keystroke.key.as_str() {
            "escape" => cx.emit(BotSheetEvent::Close),
            "tab" => self.step(!keystroke.modifiers.shift, window, cx),
            "enter" if secondary => self.save(cx),
            _ if press && self.save_focus.is_focused(window) => self.save(cx),
            _ if press && self.off_focus.is_focused(window) => self.turn_off(cx),
            _ if press && day.is_some() => self.toggle_day(day.unwrap_or_default(), cx),
            _ if press && self.delete_focus.is_focused(window) => cx.emit(BotSheetEvent::Delete),
            _ if press && self.close_focus.is_focused(window) => cx.emit(BotSheetEvent::Close),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for BotSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = super::machine(&self.target, cx)
            .and_then(|m| m.bots.listed.as_ref())
            .and_then(|bots| bots.iter().find(|bot| bot.id == self.bot))
            .map(|bot| bot.spec.clone());
        let caption = |text: String| div().pt_1().text_xs().text_color(ui::muted()).child(text);
        let mut body = v_flex().min_w_0().gap_1();
        let mut actions = None;
        match &spec {
            Some(spec) => {
                body = body
                    .child(caption(language::text(cx, "bots.settings.folder")))
                    .child(
                        div()
                            .debug_selector(|| "bot-sheet-folder".into())
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .text_color(ui::fg())
                            .whitespace_normal()
                            .child(spec.cwd.clone()),
                    )
                    .child(caption(language::text(cx, "bots.settings.instructions")))
                    .child(
                        div()
                            .id("bot-sheet-instructions")
                            .max_h(rems(128. / 16.))
                            .scroll_y()
                            .text_xs()
                            .text_color(ui::muted())
                            .whitespace_normal()
                            .child(spec.instructions.clone()),
                    );
                if let Some((daily, buttons)) = self.daily(window, cx) {
                    body = body.child(daily);
                    actions = Some(buttons);
                }
            }
            None => {
                body = body.child(
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "bots.not_found")),
                );
            }
        }
        let delete = self.can_delete(cx).then(|| {
            div()
                .flex_none()
                .track_focus(&self.delete_focus)
                .rounded_lg()
                .border_1()
                .border_color(transparent_black())
                .focus_visible(|s| s.border_color(ui::petal()))
                .child(
                    ActionButton::new("bot-sheet-delete")
                        .ghost()
                        .small()
                        .label(language::text(cx, "bots.delete.open"))
                        .debug_selector(|| "bot-sheet-delete".into())
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(BotSheetEvent::Delete))),
                )
        });
        let title = spec.map_or_else(|| self.bot.clone(), |spec| spec.name);
        let sheet = ui::island(cx)
            .debug_selector(|| "bot-sheet".into())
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
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(BotSheetEvent::Close)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "bots.settings.on").replace("{}", &self.place)),
            )
            .child(body)
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .track_focus(&self.close_focus)
                            .rounded_lg()
                            .border_1()
                            .border_color(transparent_black())
                            .focus_visible(|s| s.border_color(ui::petal()))
                            .child(
                                ActionButton::new("bot-sheet-close")
                                    .ghost()
                                    .small()
                                    .label(language::text(cx, "bots.close"))
                                    .debug_selector(|| "bot-sheet-close".into())
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(BotSheetEvent::Close)),
                                    ),
                            ),
                    )
                    .children(delete)
                    .child(div().flex_1())
                    .children(actions),
            );
        if cx.reduce_motion() {
            sheet.into_any_element()
        } else {
            ui::popover_in("bot-sheet-in", sheet).into_any_element()
        }
    }
}
