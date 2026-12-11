//! Each machine's private bots in the navigator, under "Bots · <machine>":
//! a bot is a row that opens in place to its assignments, newest first,
//! each with the same status as a session's row; a click opens that
//! assignment's session as any other tab (attach only), or starts one whose
//! start didn't go through. "New assignment…" turns into a field there:
//! Enter queues it, starts it and opens its session once it is there. The
//! group's ＋ creates a bot in a small sheet, a bot's gear (or ⇧F10, or its
//! right click) shows its settings. Nothing starts by listing or opening a
//! bot; what each does comes from its list and the machine's sessions,
//! read again as they change.

use std::path::PathBuf;

use super::parts::{INDENT, ROW};
use super::*;
use crate::features::bots::{
    self, BotKey, BotSheet, BotSheetEvent, Composer, Doing, Launch, NewBotEvent, NewBotSheet,
};
use crate::features::explorer::{ExplorerEvent, ExplorerView};
use crate::features::remote::{self, AssignmentHistory, AssignmentRun, MachineState};
use gentle_core::remote_machines::THIS_MACHINE;
use gpui_kit::component::input::{Enter, Textarea, TextareaState};

/// What a focusable row of a machine's bots is.
#[derive(Clone)]
enum Row {
    Header(String),
    Bot(BotKey),
    Assignment(BotKey, String),
    ShowAll(BotKey),
    NewAssignment(BotKey),
}

impl Row {
    fn target(&self) -> &str {
        match self {
            Row::Header(target) => target,
            Row::Bot(key)
            | Row::Assignment(key, _)
            | Row::ShowAll(key)
            | Row::NewAssignment(key) => &key.0,
        }
    }

    fn focus_key(&self) -> String {
        match self {
            Row::Header(target) => format!("group:{target}"),
            Row::Bot((target, bot)) => format!("bot:{target}:{bot}"),
            Row::Assignment((target, bot), id) => format!("assignment:{target}:{bot}:{id}"),
            Row::ShowAll((target, bot)) => format!("all:{target}:{bot}"),
            Row::NewAssignment((target, bot)) => format!("new:{target}:{bot}"),
        }
    }
}

/// What an assignment's row shows.
struct Line {
    id: String,
    title: String,
    doing: Doing,
    session: Option<remote::SessionRef>,
    reason: Option<String>,
}

/// A row's left padding under its group, in px at 100 %.
const BOT_INDENT: f32 = 6. + INDENT - 14.;
const ASSIGNMENT_INDENT: f32 = BOT_INDENT + 12.;

impl Workspace {
    /// Machine `target`'s bots, while searching only those whose name has
    /// `query`; `None` when a search leaves none.
    pub(super) fn bots_sidebar(
        &self,
        target: &str,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let machine = bots::machine(target, cx);
        let searching = !query.is_empty();
        let listed: Vec<_> = machine
            .and_then(|m| m.bots.listed.as_ref())
            .into_iter()
            .flatten()
            .filter(|bot| !searching || bot.spec.name.to_lowercase().contains(query))
            .map(|bot| (bot.id.clone(), bot.spec.name.clone()))
            .collect();
        if searching && listed.is_empty() {
            return None;
        }
        let place = machine.map_or_else(
            || language::text(cx, "settings.remote.this_machine"),
            |m| {
                if m.saved.is_this_machine() {
                    language::text(cx, "settings.remote.this_machine")
                } else {
                    m.saved.name.clone()
                }
            },
        );
        let can_create = machine.is_some_and(|m| m.bots_online() && m.bots.listed.is_some());
        let note = match machine {
            None => Some("bots.connecting"),
            Some(m) if m.state == MachineState::Connecting => Some("bots.connecting"),
            Some(m) if m.state != MachineState::Connected => Some("bots.offline"),
            Some(m) if !m.bots.supported => Some("bots.note.unavailable"),
            Some(m) if m.bots.list_failed => Some("bots.note.list_failed"),
            Some(m) if m.bots.listed.is_none() => Some("bots.loading"),
            Some(_) if listed.is_empty() => Some("bots.note.empty"),
            Some(_) => None,
        };
        let mut order = Vec::new();
        let header = self.bots_header(target, &place, can_create, &mut order, cx);
        let mut rows = v_flex().flex_none().gap_px();
        if let Some(note) = note.filter(|_| !searching) {
            let retry = note == "bots.note.list_failed";
            let target_owned = target.to_owned();
            rows = rows.child(
                Self::quiet_row(language::text(cx, note), BOT_INDENT - 6.)
                    .id(SharedString::from(format!("bots-note-{target}")))
                    .debug_selector({
                        let target = target.to_owned();
                        move || format!("bots-note-{target}")
                    })
                    .whitespace_normal()
                    .h_auto()
                    .min_h(rems(ROW / 16.))
                    .when(retry, |row| {
                        row.cursor_pointer()
                            .hover(|s| s.text_color(ui::muted()))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                remote::refresh_bots(&target_owned, cx)
                            }))
                    }),
            );
        }
        for (id, name) in listed {
            let key: BotKey = (target.to_owned(), id);
            rows = rows.child(self.bot_row(&key, name, &mut order, cx));
            if self.bots.expanded.contains(&key) {
                rows = rows.children(self.assignment_rows(&key, &mut order, cx));
            }
        }
        self.bots
            .order
            .borrow_mut()
            .insert(target.to_owned(), order);
        let selector = format!("bots-group-{target}");
        let group = v_flex()
            .flex_none()
            .pt_2()
            .gap_px()
            .debug_selector(move || selector)
            .child(header);
        Some(if target == THIS_MACHINE {
            // A group of its own, after the workspaces: on a guide like theirs.
            group.child(
                rows.ml(rems(10. / 16.))
                    .pl(rems(4. / 16.))
                    .border_l_1()
                    .border_color(ui::border().opacity(0.6)),
            )
        } else {
            group.child(rows)
        })
    }

    /// "Bots · <machine>" and, where a bot can be made, its ＋; the new-bot
    /// sheet hangs below it.
    fn bots_header(
        &self,
        target: &str,
        place: &str,
        can_create: bool,
        order: &mut Vec<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = Row::Header(target.to_owned());
        let focus = self.bots.focus_handle(&row.focus_key(), cx);
        order.push(row.focus_key());
        let label: SharedString = language::text(cx, "bots.on_machine")
            .replace("{}", place)
            .into();
        let tip = label.clone();
        let sheet = self
            .bots
            .new_bot
            .as_ref()
            .filter(|(sheet, _)| sheet.read(cx).target() == target && self.overlay.is_none())
            .map(|(sheet, _)| Self::hang(sheet.clone().into_any_element()));
        let reveal =
            (self.bots.reveal.as_deref() == Some(target)).then(|| self.reveal_bots_group(cx));
        let (owner, keys) = (target.to_owned(), row.clone());
        v_flex()
            .child(
                h_flex()
                    .id(SharedString::from(format!("bots-header-{target}")))
                    .relative()
                    .track_focus(&focus)
                    .flex_none()
                    .w_full()
                    .h(rems(ROW / 16.))
                    .pl(rems(8. / 16.))
                    .pr_2()
                    .gap_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .focus_visible(|s| s.border_color(ui::petal()))
                    .when(!self.popups_open(), |d| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        this.bots_row_key(&keys, event, window, cx)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(ui::section_label(label)),
                    )
                    .when(can_create, |d| {
                        d.child(
                            h_flex()
                                .id(SharedString::from(format!("bots-new-{target}")))
                                .debug_selector({
                                    let target = target.to_owned();
                                    move || format!("bots-new-{target}")
                                })
                                .flex_none()
                                .size(rems(22. / 16.))
                                .justify_center()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|d| d.bg(ui::surface_hover()))
                                .tooltip({
                                    let tip: SharedString = language::text(cx, "bots.new").into();
                                    move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_new_bot(owner.clone(), window, cx)
                                }))
                                .child(Icon::new(IconName::Plus).xsmall().text_color(ui::muted())),
                        )
                    })
                    .children(reveal),
            )
            .children(sheet)
    }

    /// One bot: its name, what its assignments do at a glance, and its gear
    /// on hover. A click opens or closes it in place.
    fn bot_row(
        &self,
        key: &BotKey,
        name: String,
        order: &mut Vec<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = Row::Bot(key.clone());
        let focus = self.bots.focus_handle(&row.focus_key(), cx);
        order.push(row.focus_key());
        let (target, bot) = (&key.0, &key.1);
        let expanded = self.bots.expanded.contains(key);
        self.read_bot(key, expanded, cx);
        let machine = bots::machine(target, cx);
        let (working, needs_you) = machine.map_or((0, false), |m| bots::bot_doing(m, bot));
        let meta = if working > 0 {
            Some(language::text(cx, "bots.meta.working").replace("{}", &working.to_string()))
        } else if needs_you {
            Some(language::text(cx, "bots.state.needs_you"))
        } else if machine.is_some_and(|m| bots::daily_on(m, bot)) {
            Some(language::text(cx, "bots.meta.daily"))
        } else {
            None
        };
        let tip: SharedString = match &meta {
            Some(meta) => format!("{name} · {meta}"),
            None => name.clone(),
        }
        .into();
        let settings_tip: SharedString = format!(
            "{} ({})",
            language::text(cx, "bots.settings.open"),
            ui::platform_shortcut("⇧F10", "Shift+F10")
        )
        .into();
        let sheet = self
            .bots
            .sheet
            .as_ref()
            .filter(|(sheet, _)| {
                sheet.read(cx).key() == (target.as_str(), bot.as_str()) && self.overlay.is_none()
            })
            .map(|(sheet, _)| Self::hang(sheet.clone().into_any_element()));
        let selector = format!("bot-{target}-{bot}");
        let (open, menu, keys, gear) = (key.clone(), key.clone(), row.clone(), key.clone());
        v_flex()
            .child(
                h_flex()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector)
                    .group("sidebar-bot")
                    .track_focus(&focus)
                    .flex_none()
                    .w_full()
                    .h(rems(ROW / 16.))
                    .pl(rems(BOT_INDENT / 16.))
                    .pr_2()
                    .gap_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(gpui_kit::transparent_black())
                    .focus_visible(|s| s.border_color(ui::petal()))
                    .cursor_pointer()
                    .hover(|d| d.bg(ui::surface_hover()))
                    .when(!self.popups_open(), |d| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_bot(&open, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.open_bot_menu(&menu, event.position, window, cx)
                        }),
                    )
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        this.bots_row_key(&keys, event, window, cx)
                    }))
                    .child(Icon::new(IconName::Bot).xsmall().text_color(if expanded {
                        ui::fg()
                    } else {
                        ui::muted()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                            .text_color(if expanded { ui::fg() } else { ui::muted() })
                            .child(name),
                    )
                    .children(meta.map(|meta| {
                        div()
                            .flex_none()
                            .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
                            .text_color(ui::faint())
                            .child(meta)
                    }))
                    .children(super::expanded_agent_status(
                        working > 0,
                        needs_you && working == 0,
                        cx.reduce_motion(),
                    ))
                    .child(
                        div()
                            .id(SharedString::from(format!("bot-settings-{target}-{bot}")))
                            .debug_selector({
                                let selector = format!("bot-settings-{target}-{bot}");
                                move || selector
                            })
                            .flex_none()
                            .size(rems(18. / 16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .text_color(ui::faint())
                            // The same space in every row, shown on hover.
                            .invisible()
                            .group_hover("sidebar-bot", |s| s.visible())
                            .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                            .tooltip(move |window, cx| {
                                Tooltip::new(settings_tip.clone()).build(window, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_bot_sheet(&gear, window, cx)
                            }))
                            .child(Icon::new(IconName::Settings).xsmall()),
                    ),
            )
            .children(sheet)
    }

    /// An expanded bot's assignments, newest first (the first
    /// [`bots::VISIBLE_ASSIGNMENTS`] unless all are shown), then the field or
    /// row for a new one.
    fn assignment_rows(
        &self,
        key: &BotKey,
        order: &mut Vec<String>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (target, bot) = (&key.0, &key.1);
        let Some(machine) = bots::machine(target, cx) else {
            return Vec::new();
        };
        if !machine.assignments_online() {
            return vec![
                Self::quiet_row(
                    language::text(cx, "bots.assignments.unavailable"),
                    ASSIGNMENT_INDENT - 6.,
                )
                .debug_selector(|| "bot-assignments-unavailable".into())
                .into_any_element(),
            ];
        }
        let inbox = machine.assignments(bot);
        let all = self.bots.show_all.contains(key);
        let count = inbox.map_or(0, |inbox| inbox.records.len());
        let shown = if all {
            count
        } else {
            count.min(bots::VISIBLE_ASSIGNMENTS)
        };
        // What each shown row says, newest first.
        let lines: Vec<Line> = inbox
            .into_iter()
            .flat_map(|inbox| inbox.records.iter().rev().take(shown))
            .map(|record| Line {
                id: record.id.clone(),
                title: bots::title(&record.text),
                doing: bots::doing(machine, bot, record),
                session: machine.assignment_session(bot, &record.id),
                reason: bots::reason(machine, bot, &record.id),
            })
            .collect();
        let failed = inbox.is_some_and(|inbox| matches!(inbox.history, AssignmentHistory::Failed));
        let loading = inbox.is_none_or(|inbox| {
            matches!(
                inbox.history,
                AssignmentHistory::Unread | AssignmentHistory::Loading(_)
            )
        });
        let mut rows = Vec::new();
        if count == 0 && (failed || loading) {
            let retry = key.clone();
            rows.push(
                Self::quiet_row(
                    language::text(
                        cx,
                        if failed {
                            "bots.assignments.failed"
                        } else {
                            "bots.assignments.loading"
                        },
                    ),
                    ASSIGNMENT_INDENT - 6.,
                )
                .id(SharedString::from(format!(
                    "bot-assignments-state-{target}-{bot}"
                )))
                .when(failed, |row| {
                    row.cursor_pointer()
                        .debug_selector(|| "bot-assignments-failed".into())
                        .hover(|s| s.text_color(ui::muted()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            remote::refresh_assignments(&retry.0, &retry.1, cx)
                        }))
                })
                .into_any_element(),
            );
        }
        for line in lines {
            rows.push(self.assignment_row(key, line, order, cx));
        }
        if shown < count {
            let row = Row::ShowAll(key.clone());
            let focus = self.bots.focus_handle(&row.focus_key(), cx);
            order.push(row.focus_key());
            let (more, keys) = (key.clone(), row.clone());
            let selector = format!("bot-show-all-{target}-{bot}");
            rows.push(
                Self::bots_action_row(selector, &focus)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.bots.show_all.insert(more.clone());
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        this.bots_row_key(&keys, event, window, cx)
                    }))
                    .child(
                        language::text(cx, "bots.assignments.show_all")
                            .replace("{}", &count.to_string()),
                    )
                    .into_any_element(),
            );
        }
        rows.push(self.new_assignment_row(key, order, cx));
        rows
    }

    /// One assignment: its title, what it does in a word, and its status.
    fn assignment_row(
        &self,
        key: &BotKey,
        line: Line,
        order: &mut Vec<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Line {
            id,
            title,
            doing,
            session,
            reason,
        } = line;
        let row = Row::Assignment(key.clone(), id.clone());
        let focus = self.bots.focus_handle(&row.focus_key(), cx);
        order.push(row.focus_key());
        let open = session
            .as_ref()
            .and_then(|at| self.remote_session_pane(&at.machine, &at.session, cx));
        let shown = open.is_some() && open == self.focused_pane();
        let word = language::text(cx, doing.key());
        let tip: SharedString = match &reason {
            Some(reason) => format!("{title} · {word}\n{reason}"),
            None => format!("{title} · {word}"),
        }
        .into();
        let indicator = match doing {
            Doing::Working => super::expanded_agent_status(true, false, cx.reduce_motion()),
            Doing::NeedsYou => super::expanded_agent_status(false, true, cx.reduce_motion()),
            Doing::Starting => super::expanded_agent_status(true, false, cx.reduce_motion()),
            Doing::Failed => Some(super::failed_agent_status()),
            _ => None,
        };
        let selector = format!("bot-assignment-{id}");
        let tag = format!("bot-assignment-{id}-{}", doing.tag());
        let (click, keys) = (key.clone(), row.clone());
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .track_focus(&focus)
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems(ASSIGNMENT_INDENT / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|s| s.border_color(ui::petal()))
            .cursor_pointer()
            .when(shown, |d| d.bg(ui::raised()))
            .when(!shown, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_assignment(&click, &id, window, cx)
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.bots_row_key(&keys, event, window, cx)
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                    .text_color(if open.is_some() {
                        ui::fg()
                    } else {
                        ui::muted()
                    })
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .debug_selector(move || tag)
                    .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
                    .text_color(match doing {
                        Doing::NeedsYou | Doing::NotDelivered | Doing::Unconfirmed => ui::warning(),
                        _ => ui::faint(),
                    })
                    .child(word),
            )
            .children(indicator)
            .into_any_element()
    }

    /// "＋ New assignment…", or the field it turned into.
    fn new_assignment_row(
        &self,
        key: &BotKey,
        order: &mut Vec<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (target, bot) = (&key.0, &key.1);
        if let Some(composer) = self.bots.composer.as_ref().filter(|c| c.key == *key) {
            let inbox = bots::machine(target, cx).and_then(|m| m.assignments(bot));
            let attempt = inbox.and_then(|inbox| inbox.attempt.as_ref());
            let rejected = inbox.is_some_and(|inbox| inbox.rejected.is_some());
            let status = match attempt {
                Some(attempt) if attempt.is_pending() => {
                    Some(("sending", "bots.assignments.pending", false))
                }
                Some(_) => Some(("unconfirmed", "bots.assignments.unconfirmed", true)),
                None if rejected => Some(("rejected", "bots.assignments.rejected", true)),
                None => composer.error.map(|key| ("error", key, true)),
            };
            return v_flex()
                .flex_none()
                .gap_1()
                .pl(rems(ASSIGNMENT_INDENT / 16.))
                .pr_2()
                .py_1()
                // Enter (the field passes it on without a new line) sends;
                // Shift-Enter stays a new line in the field.
                .on_action(cx.listener(|this, action: &Enter, _, cx| {
                    if !action.shift {
                        this.submit_composer(cx);
                        cx.stop_propagation();
                    }
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.close_composer(true, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .rounded_lg()
                        .bg(ui::well())
                        .border_1()
                        .border_color(ui::input())
                        .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
                        .debug_selector(|| "bot-composer".into())
                        .child(Textarea::new(&composer.editor).appearance(false)),
                )
                .children(status.map(|(tag, text, warn)| {
                    div()
                        .text_size(rems(ui::SIDEBAR_METADATA_SIZE / 16.))
                        .text_color(if warn { ui::warning() } else { ui::faint() })
                        .whitespace_normal()
                        .debug_selector(move || format!("bot-composer-{tag}"))
                        .child(language::text(cx, text))
                }))
                .into_any_element();
        }
        let row = Row::NewAssignment(key.clone());
        let focus = self.bots.focus_handle(&row.focus_key(), cx);
        order.push(row.focus_key());
        let can = bots::machine(target, cx).is_some_and(|m| m.assignments_online());
        let (open, keys) = (key.clone(), row.clone());
        Self::bots_action_row(format!("bot-new-assignment-{target}-{bot}"), &focus)
            .when(can, |d| {
                d.on_click(
                    cx.listener(move |this, _, window, cx| this.open_composer(&open, window, cx)),
                )
            })
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.bots_row_key(&keys, event, window, cx)
            }))
            .gap_1()
            .child(Icon::new(IconName::Plus).xsmall())
            .child(language::text(cx, "bots.assignments.new"))
            .into_any_element()
    }

    /// A quiet row that acts: "Show all", "New assignment…".
    fn bots_action_row(selector: String, focus: &FocusHandle) -> Stateful<Div> {
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .track_focus(focus)
            .flex_none()
            .w_full()
            .h(rems(ROW / 16.))
            .pl(rems(ASSIGNMENT_INDENT / 16.))
            .pr_2()
            .rounded_md()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|s| s.border_color(ui::petal()))
            .cursor_pointer()
            .text_size(rems(ui::SIDEBAR_TEXT_SIZE / 16.))
            .text_color(ui::faint())
            .hover(|d| d.bg(ui::surface_hover()).text_color(ui::muted()))
    }

    /// A sheet hung below the row it belongs to, over everything else and
    /// kept inside the window.
    fn hang(sheet: AnyElement) -> Div {
        div().relative().w_full().h_0().child(
            deferred(
                anchored()
                    .snap_to_window_with_margin(px(8.))
                    .child(div().pt_1().child(sheet)),
            )
            .with_priority(1),
        )
    }

    /// Scrolls the group shown by the switcher into view, once drawn.
    fn reveal_bots_group(&self, cx: &Context<Self>) -> impl IntoElement {
        let scroll = self.tab_list.scroll.clone();
        let weak = cx.entity().downgrade();
        canvas(
            move |row, window, cx| {
                if let Some(by) = super::keys::reveal_by(row, scroll.bounds()) {
                    let mut offset = scroll.offset();
                    offset.y += by;
                    scroll.set_offset(offset);
                    window.on_next_frame(|window, _| window.refresh());
                }
                let _ = weak.update(cx, |this, _| this.bots.reveal = None);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Read what bot `key` does: its assignments and its daily work, each
    /// once until its machine reconnects; an expanded one's assignments
    /// again whenever its machine's sessions change.
    fn read_bot(&self, key: &BotKey, expanded: bool, cx: &mut Context<Self>) {
        let Some(machine) = bots::machine(&key.0, cx) else {
            return;
        };
        let unread = machine.assignments_online()
            && machine
                .assignments(&key.1)
                .is_none_or(|inbox| matches!(inbox.history, AssignmentHistory::Unread));
        let listed = machine.sessions_listed();
        let stale = expanded
            && machine.assignments_online()
            && self.bots.read_with.get(key) != Some(&listed);
        let daily = machine.daily_online() && machine.bot_daily(&key.1).is_none();
        if !unread && !stale && !daily {
            return;
        }
        let (key, weak) = (key.clone(), cx.entity().downgrade());
        cx.defer(move |cx| {
            if unread || stale {
                let loading = bots::machine(&key.0, cx)
                    .and_then(|m| m.assignments(&key.1))
                    .is_some_and(|inbox| matches!(inbox.history, AssignmentHistory::Loading(_)));
                if !loading {
                    remote::refresh_assignments(&key.0, &key.1, cx);
                    if stale {
                        let _ = weak.update(cx, |this, _| {
                            this.bots.read_with.insert(key.clone(), listed)
                        });
                    }
                }
            }
            if daily {
                let _ = remote::request_bot_daily(&key.0, &key.1, None, cx);
            }
        });
    }

    fn toggle_bot(&mut self, key: &BotKey, cx: &mut Context<Self>) {
        if !self.bots.expanded.remove(key) {
            self.bots.expanded.insert(key.clone());
            // Opening reads its assignments now (listing starts nothing).
            self.bots.read_with.remove(key);
        }
        cx.notify();
    }

    /// The bot's menu at `position`: a new assignment, its settings.
    fn open_bot_menu(
        &mut self,
        key: &BotKey,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let (assign, settings, delete) = (key.clone(), key.clone(), key.clone());
        let can_assign = bots::machine(&key.0, cx).is_some_and(|m| m.assignments_online());
        let can_delete = bots::machine(&key.0, cx).is_some_and(|m| m.delete_online());
        self.open_owned_menu(
            "bot-menu",
            position,
            move |menu, _, cx| {
                let (new, open, remove) = (weak.clone(), weak.clone(), weak.clone());
                let menu = menu
                    .item(
                        PopupMenuItem::new(language::text(cx, "bots.assignments.new"))
                            .icon(Icon::new(IconName::Plus))
                            .disabled(!can_assign)
                            .on_click(move |_, window, cx| {
                                let _ = new.update(cx, |this, cx| {
                                    this.bots.expanded.insert(assign.clone());
                                    this.open_composer(&assign, window, cx)
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(language::text(cx, "bots.settings.open"))
                            .icon(Icon::new(IconName::Settings))
                            .on_click(move |_, window, cx| {
                                let _ = open.update(cx, |this, cx| {
                                    this.open_bot_sheet(&settings, window, cx)
                                });
                            }),
                    );
                if !can_delete {
                    return menu;
                }
                menu.item(
                    PopupMenuItem::new(language::text(cx, "bots.delete.open"))
                        .icon(Icon::new(IconName::Trash))
                        .on_click(move |_, window, cx| {
                            let _ = remove.update(cx, |this, cx| {
                                this.confirm_delete_bot(&delete, window, cx)
                            });
                        }),
                )
            },
            window,
            cx,
        );
    }

    /// The keyboard on a bot row: Enter or Space acts like a click, → and ←
    /// open and close a bot, ↑ and ↓ move along the machine's rows, ⇧F10
    /// shows a bot's settings.
    fn bots_row_key(
        &mut self,
        row: &Row,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        let shift = keystroke.modifiers.shift;
        if keystroke.modifiers.platform || keystroke.modifiers.control || keystroke.modifiers.alt {
            return;
        }
        let key = keystroke.key.as_str();
        let step = match key {
            "down" if !shift => Some(1),
            "up" if !shift => Some(-1),
            _ => None,
        };
        if let Some(step) = step {
            if let Some(next) = self.bots.neighbour(row.target(), &row.focus_key(), step) {
                next.focus(window, cx);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        match (row, key) {
            (Row::Header(target), "enter" | "space") if !shift => {
                if bots::machine(target, cx)
                    .is_some_and(|m| m.bots_online() && m.bots.listed.is_some())
                {
                    self.open_new_bot(target.clone(), window, cx);
                }
            }
            (Row::Bot(bot), "f10") if shift => self.open_bot_sheet(bot, window, cx),
            (Row::Bot(bot), "enter" | "space") if !shift => self.toggle_bot(bot, cx),
            (Row::Bot(bot), "right") if !self.bots.expanded.contains(bot) => {
                self.toggle_bot(bot, cx)
            }
            (Row::Bot(bot), "left") if self.bots.expanded.contains(bot) => self.toggle_bot(bot, cx),
            (Row::Assignment(bot, id), "enter" | "space") if !shift => {
                self.activate_assignment(bot, id, window, cx)
            }
            (Row::ShowAll(bot), "enter" | "space") if !shift => {
                self.bots.show_all.insert(bot.clone());
                cx.notify();
            }
            (Row::NewAssignment(bot), "enter" | "space") if !shift => {
                self.open_composer(bot, window, cx)
            }
            (Row::Assignment(bot, _) | Row::ShowAll(bot) | Row::NewAssignment(bot), "left") => {
                self.bots
                    .focus_handle(&Row::Bot(bot.clone()).focus_key(), cx)
                    .focus(window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A click on an assignment: its session opens (attaching, never
    /// starting another agent); one whose start didn't go through, or that
    /// waits for one, starts, and its session opens once it is there.
    fn activate_assignment(
        &mut self,
        key: &BotKey,
        assignment: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = bots::machine(&key.0, cx) else {
            return;
        };
        if let Some(at) = machine.assignment_session(&key.1, assignment) {
            self.open_relay_session(at, true, window, cx);
        } else if bots::startable(machine, &key.1, assignment) {
            remote::request_assignment_run(&key.0, &key.1, assignment, true, cx);
            self.bots.launches.retain(|launch| {
                launch.key != *key || launch.assignment.as_deref() != Some(assignment)
            });
            self.bots.launches.push(Launch {
                key: key.clone(),
                submission: None,
                assignment: Some(assignment.to_owned()),
                started: true,
            });
        }
    }

    /// The new-assignment field under bot `key`, with the keyboard; a
    /// submission the server refused comes back in it.
    fn open_composer(&mut self, key: &BotKey, window: &mut Window, cx: &mut Context<Self>) {
        if self.bots.composer.as_ref().is_some_and(|c| c.key == *key) {
            if let Some(composer) = &self.bots.composer {
                composer
                    .editor
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            return;
        }
        let rejected = bots::machine(&key.0, cx)
            .and_then(|m| m.assignments(&key.1))
            .and_then(|inbox| inbox.rejected.clone());
        let editor = cx.new(|cx| {
            let field = TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder(language::text(cx, "bots.assignments.placeholder"));
            match rejected {
                Some(text) => field.default_value(text),
                None => field,
            }
        });
        editor.update(cx, |input, cx| input.focus(window, cx));
        self.bots.composer = Some(Composer {
            key: key.clone(),
            editor,
            sent: None,
            error: None,
        });
        cx.notify();
    }

    /// Enter in the field: queue what it says (or send again the same
    /// submission whose answer was lost), to start it once queued.
    fn submit_composer(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = &self.bots.composer else {
            return;
        };
        let key = composer.key.clone();
        let attempt = bots::machine(&key.0, cx)
            .and_then(|m| m.assignments(&key.1))
            .and_then(|inbox| inbox.attempt.as_ref())
            .map(|attempt| attempt.is_pending());
        let text = match attempt {
            Some(true) => return,
            // The same submission again: it may already be queued.
            Some(false) => None,
            None => Some(composer.editor.read(cx).value().to_string()),
        };
        let sent = remote::submit_assignment(&key.0, &key.1, text.as_deref(), cx);
        let Some(composer) = &mut self.bots.composer else {
            return;
        };
        match sent {
            Ok(submission) => {
                composer.error = None;
                composer.sent = Some(submission.clone());
                if !self
                    .bots
                    .launches
                    .iter()
                    .any(|launch| launch.submission.as_deref() == Some(submission.as_str()))
                {
                    self.bots.launches.push(Launch {
                        key,
                        submission: Some(submission),
                        assignment: None,
                        started: false,
                    });
                }
            }
            Err(error) => composer.error = Some(error),
        }
        cx.notify();
    }

    /// Esc in the field: it goes; a submission whose answer was lost is
    /// given up (it may still be queued, and then shows in the list).
    fn close_composer(&mut self, discard: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = self.bots.composer.take() else {
            return;
        };
        if discard {
            remote::start_new_assignment(&composer.key.0, &composer.key.1, cx);
        }
        self.bots
            .focus_handle(&Row::NewAssignment(composer.key).focus_key(), cx)
            .focus(window, cx);
        cx.notify();
    }

    /// Move the owner's launches along, each step once: a submission seen
    /// queued starts, a start answered opens its session.
    pub(in super::super) fn follow_bot_launches(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settle_bot_deletions(window, cx);
        if self.bots.launches.is_empty()
            && self.bots.composer.as_ref().is_none_or(|c| c.sent.is_none())
        {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            this.advance_bot_launches(window, cx)
        });
    }

    fn advance_bot_launches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The field closes once the server queued what it sent.
        if let Some(composer) = &self.bots.composer
            && let Some(sent) = &composer.sent
        {
            let queued = bots::machine(&composer.key.0, cx)
                .and_then(|m| m.assignments(&composer.key.1))
                .is_some_and(|inbox| inbox.records.iter().any(|r| r.submission_id == *sent));
            if queued {
                self.bots.composer = None;
                cx.notify();
            }
        }
        let mut start = Vec::new();
        let mut open = Vec::new();
        self.bots.launches.retain_mut(|launch| {
            let Some(machine) = bots::machine(&launch.key.0, cx) else {
                return false;
            };
            let bot = launch.key.1.as_str();
            let inbox = machine.assignments(bot);
            if let Some(submission) = &launch.submission {
                let queued = inbox.and_then(|inbox| {
                    inbox
                        .records
                        .iter()
                        .find(|record| record.submission_id == *submission)
                });
                match queued {
                    Some(record) => {
                        launch.assignment = Some(record.id.clone());
                        launch.submission = None;
                    }
                    // Still on its way, unless it was refused or given up.
                    None => {
                        return inbox
                            .and_then(|inbox| inbox.attempt.as_ref())
                            .is_some_and(|attempt| attempt.submission_id() == submission);
                    }
                }
            }
            let Some(id) = launch.assignment.clone() else {
                return false;
            };
            if !machine.assignment_runs_online() {
                return false;
            }
            let run = machine.assignment_run(bot, &id);
            if !launch.started {
                if run.is_none() {
                    // Its run comes with the list being read.
                    return inbox.is_some_and(|inbox| {
                        matches!(
                            inbox.history,
                            AssignmentHistory::Unread | AssignmentHistory::Loading(_)
                        )
                    });
                }
                launch.started = true;
                if bots::startable(machine, bot, &id) {
                    start.push((launch.key.clone(), id));
                    return true;
                }
            }
            match run {
                Some(AssignmentRun::Pending(_)) => true,
                _ => {
                    open.extend(machine.assignment_session(bot, &id));
                    false
                }
            }
        });
        for ((target, bot), id) in start {
            remote::request_assignment_run(&target, &bot, &id, true, cx);
        }
        for at in open {
            self.open_relay_session(at, true, window, cx);
        }
    }

    /// The ＋ of machine `target`'s bots: the new-bot sheet, from the folder
    /// the shown tab works in when it is on that machine.
    pub(super) fn open_new_bot(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popups(window, cx);
        self.bots.sheet = None;
        let Some(machine) = bots::machine(&target, cx) else {
            return;
        };
        let here = machine.saved.is_this_machine();
        let place = if here {
            language::text(cx, "settings.remote.this_machine")
        } else {
            machine.saved.name.clone()
        };
        let recent: Vec<String> = if here {
            self.recent_folders()
                .into_iter()
                .map(|folder| folder.to_string_lossy().into_owned())
                .collect()
        } else {
            bots::used_folders(machine)
        };
        let folder = self.shown_folder_on(&target, cx);
        let sheet = cx.new(|cx| NewBotSheet::new(target, place, folder, recent, window, cx));
        let subscription = cx.subscribe_in(
            &sheet,
            window,
            |this, sheet, event: &NewBotEvent, window, cx| match event {
                NewBotEvent::Browse(start) => {
                    this.pick_bot_folder(sheet.clone(), start.clone(), window, cx)
                }
                NewBotEvent::Created(id) => {
                    let target = sheet.read(cx).target().to_owned();
                    this.bots.new_bot = None;
                    let key = (target, id.clone());
                    this.bots.expanded.insert(key.clone());
                    this.bots
                        .focus_handle(&Row::Bot(key).focus_key(), cx)
                        .focus(window, cx);
                    cx.notify();
                }
                NewBotEvent::Close => {
                    let target = sheet.read(cx).target().to_owned();
                    this.bots.new_bot = None;
                    this.bots
                        .focus_handle(&Row::Header(target).focus_key(), cx)
                        .focus(window, cx);
                    cx.notify();
                }
            },
        );
        self.bots.new_bot = Some((sheet, subscription));
        cx.notify();
    }

    /// The folder the shown tab works in, when that tab works on machine
    /// `target`.
    fn shown_folder_on(&self, target: &str, cx: &App) -> Option<String> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        match self.focused_machine(cx) {
            None if target == THIS_MACHINE => {
                Some(self.pane_cwd(pane, cx).to_string_lossy().into_owned())
            }
            Some(machine) if machine == target => {
                let at = pane.session.as_ref()?.read(cx).remote_session()?.clone();
                remote::session_cwd(&at, cx)
                    .map(|folder| crate::features::explorer::remote_path(&folder))
            }
            _ => None,
        }
    }

    /// The explorer, to pick the new bot's folder on its machine.
    fn pick_bot_folder(
        &mut self,
        sheet: Entity<NewBotSheet>,
        start: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = sheet.read(cx).target().to_owned();
        let view = if target == THIS_MACHINE {
            let dir = start.map_or_else(|| self.active_cwd(cx), PathBuf::from);
            let recent = self.recent_folders();
            let backend = crate::features::backend::saved();
            cx.new(|cx| ExplorerView::new(dir, recent, backend, window, cx).picking())
        } else {
            let Some(name) = bots::machine(&target, cx)
                .filter(|m| m.state == MachineState::Connected)
                .map(|m| m.saved.name.clone())
            else {
                return;
            };
            cx.new(|cx| ExplorerView::remote(target.clone(), name, start, window, cx).picking())
        };
        let here = target == THIS_MACHINE;
        let subscription = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &ExplorerEvent, window, cx| match event {
                ExplorerEvent::Pick(folder) => {
                    this.close_overlay(window, cx);
                    let folder = if here {
                        folder.to_string_lossy().into_owned()
                    } else {
                        crate::features::explorer::remote_path(folder)
                    };
                    sheet.update(cx, |sheet, cx| sheet.set_folder(folder, window, cx));
                }
                ExplorerEvent::Close => this.close_overlay(window, cx),
                _ => {}
            },
        );
        self.show_overlay(Overlay::Explorer(view), subscription, window, cx);
    }

    /// Bot `key`'s settings sheet, below its row.
    fn open_bot_sheet(&mut self, key: &BotKey, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popups(window, cx);
        self.bots.new_bot = None;
        let Some(machine) = bots::machine(&key.0, cx) else {
            return;
        };
        let place = Self::machine_place(machine, cx);
        let sheet = cx.new(|cx| BotSheet::new(key.0.clone(), key.1.clone(), place, cx));
        sheet.read(cx).first_focus().focus(window, cx);
        let row = Row::Bot(key.clone()).focus_key();
        let bot = key.clone();
        let subscription = cx.subscribe_in(
            &sheet,
            window,
            move |this, _, event: &BotSheetEvent, window, cx| match event {
                BotSheetEvent::Close => {
                    this.bots.sheet = None;
                    this.bots.focus_handle(&row, cx).focus(window, cx);
                    cx.notify();
                }
                BotSheetEvent::Delete => this.confirm_delete_bot(&bot, window, cx),
            },
        );
        self.bots.sheet = Some((sheet, subscription));
        cx.notify();
    }

    /// The machine as the owner reads it: "This machine" or its name.
    fn machine_place(machine: &remote::Machine, cx: &App) -> String {
        if machine.saved.is_this_machine() {
            language::text(cx, "settings.remote.this_machine")
        } else {
            machine.saved.name.clone()
        }
    }

    /// Ask before deleting bot `target`, saying what goes and what stays;
    /// only the confirmation sends the request.
    fn confirm_delete_bot(&mut self, target: &BotKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = bots::machine(&target.0, cx).filter(|m| m.delete_online()) else {
            return;
        };
        let Some(bot) = (machine.bots.listed.iter().flatten()).find(|bot| bot.id == target.1)
        else {
            return;
        };
        let title = language::text(cx, "bots.delete.title").replace("{}", &bot.spec.name);
        let place = Self::machine_place(machine, cx);
        let why = language::text(cx, "bots.delete.why").replace("{}", &place);
        let target = target.clone();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let target = target.clone();
            alert
                .title(title.clone())
                .description(why.clone())
                .ok_text(language::text(cx, "bots.delete.ok"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    if let Err(why) = remote::request_bot_delete(&target.0, &target.1, cx) {
                        // Not sent, not eligible or already pending: the same dialog as a refusal.
                        remote::refuse_bot_delete(&target.0, why, cx);
                    }
                    true
                })
        });
    }

    /// What deleting a bot leaves behind in the sidebar: its sheet and its
    /// field go once its server no longer lists it, and a refusal is shown.
    fn settle_bot_deletions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone = |target: &str, bot: &str, cx: &App| {
            bots::machine(target, cx)
                .and_then(|m| m.bots.listed.as_ref())
                .is_some_and(|bots| bots.iter().all(|listed| listed.id != bot))
        };
        if (self.bots.sheet.as_ref()).is_some_and(|(sheet, _)| {
            let (target, bot) = sheet.read(cx).key();
            gone(target, bot, cx)
        }) {
            self.bots.sheet = None;
        }
        if (self.bots.composer.as_ref()).is_some_and(|c| gone(&c.key.0, &c.key.1, cx)) {
            self.bots.composer = None;
        }
        if let Some(reason) = remote::take_bot_delete_refusal(cx) {
            let title = language::text(cx, "bots.delete.failed");
            cx.defer_in(window, move |_, window, cx| {
                window.open_alert_dialog(cx, move |alert, _, _| {
                    alert.title(title.clone()).description(reason.clone())
                });
            });
        }
    }

    /// The switcher's Bots item: the navigator shows (vertical tabs,
    /// expanded) with machine `target`'s bots in view and the keyboard on
    /// their heading.
    pub(in super::super) fn reveal_bots(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popups(window, cx);
        self.set_tab_layout(TabLayout::Vertical, cx);
        self.set_sidebar_compact(false, cx);
        self.bots
            .focus_handle(&Row::Header(target.clone()).focus_key(), cx)
            .focus(window, cx);
        self.bots.reveal = Some(target);
        cx.notify();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::super::{
        Overlay, Space, TabLayout, Workspace, render::tests::drawn_workspace,
    };
    use super::super::machines::launcher_tests::{next_record, redraw_until};
    use crate::features::remote::{self, AssignmentHistory, SavedMachine};
    use gentle_core::remote_machines::SshAddress;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext, px};
    use pi_rpc::remote::relay::{
        self as wire, Activity, AssignmentState, BotAssignment, BotDefinition, BotSpec, SessionInfo,
    };
    use pi_rpc::remote::{Connection, Stream};
    use serde_json::{Value, json};

    const LOCAL: &str = "local://this-machine";
    const STUDIO: &str = "ssh://me@studio";
    const BOT: &str = "0000000000000001";
    const OTHER: &str = "0000000000000002";

    fn ipc() -> (Connection, Connection) {
        let (desktop, relay) = std::os::unix::net::UnixStream::pair().unwrap();
        (
            Connection::plain(Stream::Unix(desktop), "relay".into()).unwrap(),
            Connection::plain(Stream::Unix(relay), "desktop".into()).unwrap(),
        )
    }

    fn studio() -> SavedMachine {
        SavedMachine::over_ssh(&SshAddress::parse(STUDIO).unwrap())
    }

    /// `saved` connected, its server saying `hello`: the server's end.
    fn attach(cx: &mut VisualTestContext, saved: &SavedMachine, hello: &Value) -> Connection {
        let (placeholder, _peer) = ipc();
        let (desktop, relay) = ipc();
        cx.update(|_, cx| {
            remote::serve_machine(saved.clone(), placeholder, hello, Vec::new(), cx);
            remote::reconnect(&saved.fingerprint, Some(desktop), hello, cx);
        });
        relay
    }

    /// The next request of `kind` the server gets; others are passed over.
    fn next_of(cx: &mut VisualTestContext, relay: &Connection, kind: &str) -> Value {
        loop {
            let record = next_record(cx, relay);
            if record["type"] == kind {
                return record;
            }
        }
    }

    /// Every request the server has, after the app settled.
    fn drain(cx: &mut VisualTestContext, relay: &Connection) -> Vec<Value> {
        cx.run_until_parked();
        let incoming = relay.incoming();
        std::iter::from_fn(|| incoming.try_recv().ok()).collect()
    }

    fn id(request: &Value) -> &str {
        request["id"].as_str().unwrap()
    }

    fn sel(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    fn drawn(cx: &mut VisualTestContext, selector: &str) -> bool {
        cx.debug_bounds(sel(selector.into())).is_some()
    }

    fn click(cx: &mut VisualTestContext, selector: &str) {
        let selector = sel(selector.into());
        redraw_until(cx, |cx| cx.debug_bounds(selector).is_some());
        let at = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }

    fn bot(id: &str, name: &str, cwd: &str) -> BotDefinition {
        BotDefinition {
            id: id.into(),
            spec: BotSpec {
                name: name.into(),
                instructions: "Review the notes".into(),
                cwd: cwd.into(),
            },
        }
    }

    fn record(bot: &str, id: &str, text: &str) -> BotAssignment {
        BotAssignment {
            id: id.into(),
            bot_id: bot.into(),
            submission_id: format!("work-{id}"),
            text: text.into(),
            state: AssignmentState::Queued,
        }
    }

    fn live(session: &str) -> Value {
        json!({"state": "delivered", "sessionId": session, "sessionAvailable": true})
    }

    fn queued() -> Value {
        json!({"state": "queued", "sessionId": null, "sessionAvailable": false})
    }

    /// Answer list `request` of `bot` with `records` and their `runs`.
    fn list(
        relay: &Connection,
        request: &Value,
        bot: &str,
        records: &[BotAssignment],
        runs: Value,
    ) {
        let mut reply = wire::bot_assignments(id(request), bot, records);
        reply["runs"] = runs;
        relay.send(&reply).unwrap();
    }

    fn runs_hello() -> Value {
        json!({"botDefinitions": true, "botAssignments": true, "botAssignmentRuns": true})
    }

    /// A vertical navigator `width` px wide at `scale`, on a workspace in
    /// `root`, with reduced motion and the machines loaded.
    fn window(
        cx: &mut TestAppContext,
        root: std::path::PathBuf,
        width: f32,
        scale: f32,
    ) -> (Entity<Workspace>, VisualTestContext) {
        cx.executor().allow_parking();
        let (workspace, mut cx) = drawn_workspace(cx, Space::new("app".into(), root), width, scale);
        cx.update(|_, cx| {
            cx.set_reduce_motion(true);
            remote::load(None, None, false, cx);
            workspace.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Vertical, cx));
        });
        (workspace, cx)
    }

    /// `bots` listed on the machine whose server is `relay`, their rows
    /// drawn.
    fn listed(
        cx: &mut VisualTestContext,
        relay: &Connection,
        target: &str,
        bots: &[BotDefinition],
    ) {
        let request = next_of(cx, relay, "bot_list");
        relay.send(&wire::bots(id(&request), bots)).unwrap();
        let rows: Vec<String> = bots
            .iter()
            .map(|b| format!("bot-{target}-{}", b.id))
            .collect();
        redraw_until(cx, |cx| rows.iter().all(|row| drawn(cx, row)));
    }

    /// Open `bot` of `target`, answering its first read and the one opening
    /// it makes with `records` and `runs`.
    fn expand(
        cx: &mut VisualTestContext,
        relay: &Connection,
        target: &str,
        bot: &str,
        records: &[BotAssignment],
        runs: Value,
    ) {
        let first = next_of(cx, relay, "bot_assignment_list");
        assert_eq!(first["botId"], bot);
        list(relay, &first, bot, records, runs.clone());
        click(cx, &format!("bot-{target}-{bot}"));
        let again = next_of(cx, relay, "bot_assignment_list");
        assert_eq!(again["botId"], bot);
        list(relay, &again, bot, records, runs);
        // The rows wait for that answer: until it is in, the list says it is
        // loading, one row above the field.
        redraw_until(cx, |cx| answered(cx, target, bot));
        redraw_until(cx, |cx| {
            drawn(cx, &format!("bot-new-assignment-{target}-{bot}"))
        });
    }

    /// Whether the assignments of `bot` on `target` are its server's last
    /// answer, with none on its way.
    fn answered(cx: &mut VisualTestContext, target: &str, bot: &str) -> bool {
        cx.update(|_, cx| {
            crate::features::bots::machine(target, cx).is_some_and(|machine| {
                machine
                    .assignments(bot)
                    .is_some_and(|inbox| matches!(inbox.history, AssignmentHistory::Ready))
            })
        })
    }

    /// `sessions` listed by the server at `relay`, the window drawn with
    /// them (they move the rows below them).
    fn sessions(
        cx: &mut VisualTestContext,
        relay: &Connection,
        target: &str,
        sessions: &[SessionInfo],
    ) {
        relay.send(&wire::sessions(sessions)).unwrap();
        let count = sessions.len();
        redraw_until(cx, |cx| {
            cx.update(|_, cx| {
                crate::features::bots::machine(target, cx)
                    .is_some_and(|m| m.sessions.len() == count)
            })
        });
    }

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "gentle-bots-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[gpui_kit::test]
    fn a_bot_is_created_with_a_folder_picked_on_this_machine_or_another(cx: &mut TestAppContext) {
        let scratch = Scratch::new("pick");
        let (workspace, mut cx) = window(cx, scratch.0.clone(), 720., 1.5);
        let defs = json!({"botDefinitions": true});
        let local = attach(&mut cx, &SavedMachine::this_machine(), &defs);
        let studio_relay = attach(&mut cx, &studio(), &defs);
        // A session of the studio works in /srv/app: its sheet offers it.
        listed(&mut cx, &local, LOCAL, &[]);
        listed(&mut cx, &studio_relay, STUDIO, &[]);
        let mut session = SessionInfo::named("0000000000000009", "App");
        session.cwd = Some("/srv/app".into());
        sessions(&mut cx, &studio_relay, STUDIO, &[session]);
        let explorer = |cx: &mut VisualTestContext| {
            workspace.read_with(cx, |ws, _| {
                matches!(ws.overlay, Some((Overlay::Explorer(_), _)))
            })
        };

        // This machine: the keyboard goes name → folder, whose Enter browses.
        click(&mut cx, &format!("bots-new-{LOCAL}"));
        redraw_until(&mut cx, |cx| drawn(cx, "new-bot-sheet"));
        let sheet = cx.debug_bounds("new-bot-sheet").unwrap();
        assert!(
            sheet.left() >= px(0.) && sheet.right() <= px(720.),
            "{sheet:?}"
        );
        cx.simulate_input("Notes");
        cx.simulate_keystrokes("tab enter");
        redraw_until(&mut cx, |cx| explorer(cx) && drawn(cx, "explorer-crumb-0"));
        assert!(
            !drawn(&mut cx, "new-bot-sheet"),
            "the sheet waits under the explorer"
        );
        click(&mut cx, "explorer-pick");
        redraw_until(&mut cx, |cx| !explorer(cx) && drawn(cx, "new-bot-sheet"));
        // Picking moved the keyboard on to what the bot is for.
        cx.simulate_input("Review the notes");
        click(&mut cx, "new-bot-create");
        let create = next_of(&mut cx, &local, "bot_create");
        let folder = scratch.0.to_string_lossy().into_owned();
        assert_eq!(
            create["bot"],
            json!({"name": "Notes", "cwd": folder, "instructions": "Review the notes"})
        );
        local
            .send(&wire::bot_created(id(&create), &bot(BOT, "Notes", &folder)))
            .unwrap();
        redraw_until(&mut cx, |cx| {
            !drawn(cx, "new-bot-sheet") && drawn(cx, &format!("bot-{LOCAL}-{BOT}"))
        });

        // The studio: a folder its sessions use, then the explorer there.
        click(&mut cx, &format!("bots-new-{STUDIO}"));
        cx.simulate_input("Studio notes");
        click(&mut cx, "new-bot-recent-0");
        click(&mut cx, "new-bot-browse");
        let browse = next_of(&mut cx, &studio_relay, "browse");
        assert_eq!(browse["path"], "/srv/app", "it starts on the folder chosen");
        studio_relay
            .send(&wire::folder(id(&browse), "/srv/app", &[]))
            .unwrap();
        click(&mut cx, "explorer-crumb-1");
        let up = next_of(&mut cx, &studio_relay, "browse");
        assert_eq!(up["path"], "/srv");
        studio_relay
            .send(&wire::folder(id(&up), "/srv", &[]))
            .unwrap();
        redraw_until(&mut cx, |cx| !drawn(cx, "explorer-crumb-2"));
        click(&mut cx, "explorer-pick");
        redraw_until(&mut cx, |cx| drawn(cx, "new-bot-sheet"));
        cx.simulate_input("Watch the app");
        let create_button = cx.debug_bounds("new-bot-create").unwrap();
        assert!(create_button.right() <= px(720.));
        click(&mut cx, "new-bot-create");
        let create = next_of(&mut cx, &studio_relay, "bot_create");
        assert_eq!(
            create["bot"],
            json!({"name": "Studio notes", "cwd": "/srv", "instructions": "Watch the app"})
        );
        // Reconnected before the answer: it may exist; nothing is sent again.
        let (desktop, after) = ipc();
        cx.update(|_, cx| remote::reconnect(STUDIO, Some(desktop), &defs, cx));
        redraw_until(&mut cx, |cx| drawn(cx, "new-bot-unconfirmed"));
        assert!(!drawn(&mut cx, "new-bot-create"));
        listed(&mut cx, &after, STUDIO, &[bot(BOT, "Studio notes", "/srv")]);
        assert!(
            drain(&mut cx, &after)
                .iter()
                .all(|request| request["type"] != "bot_create"),
            "create was sent again"
        );
    }

    #[gpui_kit::test]
    fn opening_a_bot_lists_its_assignments_as_they_are_and_starts_nothing(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        // Tall enough for every row once all show.
        cx.simulate_resize(gpui_kit::size(px(1280.), px(1200.)));
        let relay = attach(&mut cx, &studio(), &runs_hello());
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        let ids: Vec<String> = (10..20).map(|n| format!("00000000000000{n}")).collect();
        let records: Vec<_> = ids
            .iter()
            .map(|id| record(BOT, id, &format!("Work {id}\nmore detail")))
            .collect();
        let mut runs = serde_json::Map::new();
        for id in &ids {
            runs.insert(id.clone(), queued());
        }
        runs.insert(ids[9].clone(), live("0000000000000021"));
        runs.insert(ids[8].clone(), live("0000000000000022"));
        runs.insert(ids[7].clone(), live("0000000000000023"));
        runs.insert(
            ids[6].clone(),
            json!({"state": "notDelivered", "sessionId": null, "sessionAvailable": false,
                "reason": "the bot workspace is unavailable"}),
        );
        let listed_sessions = [
            ("0000000000000021", Activity::Working),
            ("0000000000000022", Activity::Waiting),
            ("0000000000000023", Activity::Idle),
        ]
        .map(|(id, activity)| SessionInfo {
            activity: Some(activity),
            ..SessionInfo::named(id, "Notes")
        });
        sessions(&mut cx, &relay, STUDIO, &listed_sessions);
        expand(&mut cx, &relay, STUDIO, BOT, &records, runs.into());
        let row = |n: usize, tag: &str| format!("bot-assignment-{}-{tag}", ids[n]);
        for (n, tag) in [
            (9, "working"),
            (8, "needs-you"),
            (7, "idle"),
            (6, "not-delivered"),
            (5, "queued"),
        ] {
            assert!(drawn(&mut cx, &row(n, tag)), "{}", row(n, tag));
        }
        // Newest first, eight of them, then the rest on request.
        let y = |cx: &mut VisualTestContext, n: usize| {
            cx.debug_bounds(sel(format!("bot-assignment-{}", ids[n])))
                .unwrap()
                .top()
        };
        assert!(y(&mut cx, 9) < y(&mut cx, 8) && y(&mut cx, 8) < y(&mut cx, 2));
        assert!(!drawn(&mut cx, &format!("bot-assignment-{}", ids[1])));
        click(&mut cx, &format!("bot-show-all-{STUDIO}-{BOT}"));
        redraw_until(&mut cx, |cx| {
            drawn(cx, &format!("bot-assignment-{}", ids[0]))
        });
        assert!(
            drain(&mut cx, &relay)
                .iter()
                .all(|request| request["type"] != "bot_assignment_start"),
            "listing started work"
        );
    }

    #[gpui_kit::test]
    fn a_new_assignment_is_queued_started_once_and_its_session_opens(cx: &mut TestAppContext) {
        let (workspace, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(&mut cx, &studio(), &runs_hello());
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        expand(&mut cx, &relay, STUDIO, BOT, &[], json!({}));
        click(&mut cx, &format!("bot-new-assignment-{STUDIO}-{BOT}"));
        redraw_until(&mut cx, |cx| drawn(cx, "bot-composer"));
        // A pasted text keeps its lines; Enter sends it.
        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                "Fix the login\nthen add a test".into(),
            ))
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        cx.simulate_keystrokes("enter");
        let submit = next_of(&mut cx, &relay, "bot_assignment_submit");
        assert_eq!(submit["text"], "Fix the login\nthen add a test");
        let assignment = "0000000000000031";
        let queued_record = BotAssignment {
            submission_id: submit["submissionId"].as_str().unwrap().into(),
            ..record(BOT, assignment, "Fix the login\nthen add a test")
        };
        relay
            .send(&wire::bot_assignment_submitted(id(&submit), &queued_record))
            .unwrap();
        let read = next_of(&mut cx, &relay, "bot_assignment_list");
        list(
            &relay,
            &read,
            BOT,
            &[queued_record],
            json!({assignment: queued()}),
        );
        let start = next_of(&mut cx, &relay, "bot_assignment_start");
        assert_eq!(
            start,
            json!({"type": "bot_assignment_start", "id": start["id"], "botId": BOT,
                "assignmentId": assignment})
        );
        let session = "0000000000000032";
        relay
            .send(
                &json!({"type": "bot_assignment_run", "id": start["id"], "botId": BOT,
                "assignmentId": assignment, "state": "delivered", "sessionId": session,
                "sessionAvailable": true}),
            )
            .unwrap();
        assert_eq!(next_of(&mut cx, &relay, "attach"), wire::attach(session));
        redraw_until(&mut cx, |cx| !drawn(cx, "bot-composer"));
        assert!(
            drain(&mut cx, &relay)
                .iter()
                .all(|request| request["type"] != "bot_assignment_start"),
            "started twice"
        );
        workspace.read_with(&cx, |ws, cx| {
            assert!(ws.active_session().is_some_and(|tab| {
                tab.read(cx)
                    .remote_session()
                    .is_some_and(|at| at.session == session)
            }));
        });
    }

    #[gpui_kit::test]
    fn an_idle_assignment_attaches_to_its_session_without_starting_an_agent(
        cx: &mut TestAppContext,
    ) {
        let scratch = Scratch::new("attach");
        // A folder that isn't there: a new local agent couldn't start in it.
        let (workspace, mut cx) = window(cx, scratch.0.join("not-present"), 1280., 1.);
        let relay = attach(&mut cx, &SavedMachine::this_machine(), &runs_hello());
        listed(&mut cx, &relay, LOCAL, &[bot(BOT, "Notes", "/srv")]);
        let assignment = "0000000000000041";
        let session = "0000000000000042";
        sessions(
            &mut cx,
            &relay,
            LOCAL,
            &[SessionInfo {
                activity: Some(Activity::Idle),
                ..SessionInfo::named(session, "Notes")
            }],
        );
        expand(
            &mut cx,
            &relay,
            LOCAL,
            BOT,
            &[record(BOT, assignment, "Review the notes")],
            json!({assignment: live(session)}),
        );
        assert!(drawn(&mut cx, &format!("bot-assignment-{assignment}-idle")));
        let tabs =
            |cx: &mut VisualTestContext| workspace.read_with(cx, |ws, _| ws.spaces[0].tabs.len());
        let before = tabs(&mut cx);
        click(&mut cx, &format!("bot-assignment-{assignment}"));
        assert_eq!(next_of(&mut cx, &relay, "attach"), wire::attach(session));
        assert_eq!(tabs(&mut cx), before + 1);
        // Again: the tab it has shows; nothing else is asked.
        click(&mut cx, &format!("bot-assignment-{assignment}"));
        assert_eq!(tabs(&mut cx), before + 1);
        let asked = drain(&mut cx, &relay);
        assert!(
            asked.iter().all(|r| r["type"] != "attach"
                && r["type"] != "open"
                && r["type"] != "bot_assignment_start"),
            "{asked:?}"
        );
    }

    #[gpui_kit::test]
    fn an_assignment_whose_start_failed_starts_on_click_once(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 0.8);
        let relay = attach(&mut cx, &studio(), &runs_hello());
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        let assignment = "0000000000000051";
        expand(
            &mut cx,
            &relay,
            STUDIO,
            BOT,
            &[record(BOT, assignment, "Review the notes")],
            json!({assignment: {"state": "notDelivered", "sessionId": null,
                "sessionAvailable": false, "reason": "the bot workspace is unavailable"}}),
        );
        let row = format!("bot-assignment-{assignment}");
        assert!(drawn(&mut cx, &format!("{row}-not-delivered")));
        click(&mut cx, &row);
        let start = next_of(&mut cx, &relay, "bot_assignment_start");
        assert_eq!(start["assignmentId"], assignment);
        redraw_until(&mut cx, |cx| drawn(cx, &format!("{row}-starting")));
        click(&mut cx, &row);
        assert!(
            drain(&mut cx, &relay)
                .iter()
                .all(|request| request["type"] != "bot_assignment_start"),
            "a second click started it again"
        );
        let session = "0000000000000052";
        relay
            .send(
                &json!({"type": "bot_assignment_run", "id": start["id"], "botId": BOT,
                "assignmentId": assignment, "state": "delivered", "sessionId": session,
                "sessionAvailable": true}),
            )
            .unwrap();
        assert_eq!(next_of(&mut cx, &relay, "attach"), wire::attach(session));
    }

    #[gpui_kit::test]
    fn daily_work_is_saved_and_turned_off_from_the_bots_sheet(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botActivations": true}),
        );
        listed(
            &mut cx,
            &relay,
            STUDIO,
            &[bot(BOT, "Notes", "/srv"), bot(OTHER, "Other", "/srv")],
        );
        let answer = |request: &Value, bot: &str, daily: Value| {
            relay
                .send(&json!({"type": "bot_activation_daily", "id": request["id"],
                    "botId": bot, "daily": daily}))
                .unwrap();
        };
        // Each bot's daily work is read once, to say "scheduled".
        let mut reads = [
            next_of(&mut cx, &relay, "bot_activation_daily_get"),
            next_of(&mut cx, &relay, "bot_activation_daily_get"),
        ];
        reads.sort_by_key(|read| read["botId"].as_str().unwrap().to_string());
        answer(
            &reads[1],
            OTHER,
            json!({"workKey": "daily", "text": "Other work."}),
        );
        // An answer naming another bot is not this bot's.
        answer(&reads[0], OTHER, json!(null));
        answer(&reads[0], BOT, json!(null));

        let row = format!("bot-{STUDIO}-{BOT}");
        let at = cx.debug_bounds(sel(row)).unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::none());
        click(&mut cx, &format!("bot-settings-{STUDIO}-{BOT}"));
        redraw_until(&mut cx, |cx| drawn(cx, "bot-sheet"));
        assert!(drawn(&mut cx, "bot-daily-hint"));
        assert!(drawn(&mut cx, "bot-sheet-folder"), "its folder shows");
        let read = next_of(&mut cx, &relay, "bot_activation_daily_get");
        assert_eq!(read["botId"], BOT);
        answer(&read, BOT, json!(null));
        redraw_until(&mut cx, |cx| drawn(cx, "bot-daily-none"));
        assert!(!drawn(&mut cx, "bot-daily-turn-off"));
        // A server that reports no clock takes no time or days.
        assert!(!drawn(&mut cx, "bot-daily-time"));
        assert!(!drawn(&mut cx, "bot-daily-day-1"));
        // Its editor has the keyboard.
        cx.simulate_input("Check the inbox.");
        click(&mut cx, "bot-daily-save");
        let saved = next_of(&mut cx, &relay, "bot_activation_daily_set");
        assert_eq!(
            saved,
            json!({"type": "bot_activation_daily_set", "id": saved["id"], "botId": BOT,
                "daily": {"workKey": "daily", "text": "Check the inbox."}})
        );
        answer(
            &saved,
            BOT,
            json!({"workKey": "daily", "text": "Check the inbox."}),
        );
        redraw_until(&mut cx, |cx| drawn(cx, "bot-daily-on"));
        click(&mut cx, "bot-daily-turn-off");
        let off = next_of(&mut cx, &relay, "bot_activation_daily_set");
        assert_eq!(off["daily"], json!(null));
        assert_eq!(off["botId"], BOT);
        answer(&off, BOT, json!(null));
        redraw_until(&mut cx, |cx| drawn(cx, "bot-daily-none"));
        cx.simulate_keystrokes("escape");
        redraw_until(&mut cx, |cx| !drawn(cx, "bot-sheet"));
    }

    #[gpui_kit::test]
    fn scheduled_work_takes_a_time_and_weekdays_on_the_machine_clock(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botActivations": true}),
        );
        listed(
            &mut cx,
            &relay,
            STUDIO,
            &[bot(BOT, "Notes", "/srv"), bot(OTHER, "Other", "/srv")],
        );
        // A read names the machine's clock; a change's answer doesn't.
        let answer = |request: &Value, daily: &Value, read: bool| {
            let mut reply = json!({"type": "bot_activation_daily", "id": request["id"],
                "botId": request["botId"], "daily": daily});
            if read {
                reply["clock"] = json!({"time": "14:05", "utcOffsetMinutes": -300});
            }
            relay.send(&reply).unwrap();
        };
        for _ in 0..2 {
            let read = next_of(&mut cx, &relay, "bot_activation_daily_get");
            answer(&read, &json!(null), true);
        }
        let open = |cx: &mut VisualTestContext, bot: &str| {
            let at = cx.debug_bounds(sel(format!("bot-{STUDIO}-{bot}"))).unwrap();
            cx.simulate_mouse_move(at.center(), None, Modifiers::none());
            click(cx, &format!("bot-settings-{STUDIO}-{bot}"));
            redraw_until(cx, |cx| drawn(cx, "bot-sheet"));
        };
        let select_all = if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        };

        open(&mut cx, BOT);
        let read = next_of(&mut cx, &relay, "bot_activation_daily_get");
        let rule = json!({"workKey": "notes", "text": "Review.", "time": "09:00",
            "days": [1, 2, 3, 4, 5]});
        answer(&read, &rule, true);
        redraw_until(&mut cx, |cx| drawn(cx, "bot-daily-when"));
        assert!(drawn(&mut cx, "bot-daily-clock"));
        assert!(!drawn(&mut cx, "bot-daily-hint"));
        // Saturday on, Wednesday off, and 07:30.
        click(&mut cx, "bot-daily-day-6");
        click(&mut cx, "bot-daily-day-3");
        click(&mut cx, "bot-daily-time");
        cx.simulate_keystrokes(select_all);
        cx.simulate_input("7:3");
        click(&mut cx, "bot-daily-save");
        assert!(
            drain(&mut cx, &relay).is_empty(),
            "an invalid time is not sent"
        );
        click(&mut cx, "bot-daily-time");
        cx.simulate_keystrokes(select_all);
        cx.simulate_input("07:30");
        click(&mut cx, "bot-daily-save");
        let saved = next_of(&mut cx, &relay, "bot_activation_daily_set");
        let changed = json!({"workKey": "notes", "text": "Review.", "time": "07:30",
            "days": [1, 2, 4, 5, 6]});
        assert_eq!(saved["daily"], changed);
        answer(&saved, &changed, false);
        redraw_until(&mut cx, |cx| {
            drawn(cx, "bot-daily-on") && !drawn(cx, "bot-daily-pending")
        });
        assert!(drawn(&mut cx, "bot-daily-when"), "the clock is still known");
        assert!(drawn(&mut cx, "bot-daily-clock"));
        cx.simulate_keystrokes("escape");
        redraw_until(&mut cx, |cx| !drawn(cx, "bot-sheet"));

        // A rule from before chosen times stays at 00:00 UTC until its
        // time or days change.
        open(&mut cx, OTHER);
        let read = next_of(&mut cx, &relay, "bot_activation_daily_get");
        let old = json!({"workKey": "old", "text": "Old work."});
        answer(&read, &old, true);
        redraw_until(&mut cx, |cx| drawn(cx, "bot-daily-on"));
        assert!(drawn(&mut cx, "bot-daily-hint"));
        assert!(!drawn(&mut cx, "bot-daily-when"));
        click(&mut cx, "bot-daily-save");
        let saved = next_of(&mut cx, &relay, "bot_activation_daily_set");
        assert_eq!(saved["daily"], old);
        answer(&saved, &old, false);
        redraw_until(&mut cx, |cx| !drawn(cx, "bot-daily-pending"));
        click(&mut cx, "bot-daily-day-0");
        click(&mut cx, "bot-daily-save");
        let saved = next_of(&mut cx, &relay, "bot_activation_daily_set");
        assert_eq!(
            saved["daily"],
            json!({"workKey": "old", "text": "Old work.", "time": "00:00",
                "days": [1, 2, 3, 4, 5, 6]})
        );
    }

    #[gpui_kit::test]
    fn a_machine_without_private_bots_says_so_and_offers_no_plus(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let _local = attach(&mut cx, &SavedMachine::this_machine(), &json!({}));
        let _studio = attach(&mut cx, &studio(), &json!({}));
        let notices = cx.update(|window, cx| window.notifications(cx).len());
        for target in [LOCAL, STUDIO] {
            redraw_until(&mut cx, |cx| drawn(cx, &format!("bots-note-{target}")));
            assert!(!drawn(&mut cx, &format!("bots-new-{target}")), "{target}");
        }
        assert_eq!(
            cx.update(|window, cx| window.notifications(cx).len()),
            notices
        );
    }

    #[gpui_kit::test]
    fn late_answers_after_switching_bot_or_machine_change_nothing(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let local = attach(&mut cx, &SavedMachine::this_machine(), &runs_hello());
        let studio_relay = attach(&mut cx, &studio(), &runs_hello());
        listed(&mut cx, &local, LOCAL, &[bot(BOT, "Notes", "/srv")]);
        listed(&mut cx, &studio_relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        let assignment = "0000000000000061";
        let records = [record(BOT, assignment, "Review the notes")];
        // The studio's read, answered by this machine's server, is ignored.
        let studio_read = next_of(&mut cx, &studio_relay, "bot_assignment_list");
        list(
            &local,
            &studio_read,
            BOT,
            &records,
            json!({assignment: live("0000000000000062")}),
        );
        expand(
            &mut cx,
            &local,
            LOCAL,
            BOT,
            &records,
            json!({assignment: queued()}),
        );
        let row = format!("bot-assignment-{assignment}");
        assert!(drawn(&mut cx, &format!("{row}-queued")));
        click(&mut cx, &row);
        let start = next_of(&mut cx, &local, "bot_assignment_start");
        // Switched to the studio's bot meanwhile.
        click(&mut cx, &format!("bot-{LOCAL}-{BOT}"));
        list(
            &studio_relay,
            &studio_read,
            BOT,
            &records,
            json!({assignment: queued()}),
        );
        click(&mut cx, &format!("bot-{STUDIO}-{BOT}"));
        let read = next_of(&mut cx, &studio_relay, "bot_assignment_list");
        list(
            &studio_relay,
            &read,
            BOT,
            &records,
            json!({assignment: queued()}),
        );
        redraw_until(&mut cx, |cx| drawn(cx, &format!("{row}-queued")));
        // This machine's start answered on the studio's connection, and for
        // another bot on its own: neither is its answer.
        let mut wrong = json!({"type": "bot_assignment_run", "id": start["id"], "botId": BOT,
            "assignmentId": assignment, "state": "delivered", "sessionId": "0000000000000063",
            "sessionAvailable": true});
        studio_relay.send(&wrong).unwrap();
        wrong["botId"] = json!(OTHER);
        local.send(&wrong).unwrap();
        cx.run_until_parked();
        assert!(drawn(&mut cx, &format!("{row}-queued")));
        assert!(!drawn(&mut cx, &format!("{row}-idle")));
        let asked: Vec<Value> = drain(&mut cx, &local)
            .into_iter()
            .chain(drain(&mut cx, &studio_relay))
            .collect();
        assert!(
            asked
                .iter()
                .all(|r| r["type"] != "attach" && r["type"] != "bot_assignment_start"),
            "{asked:?}"
        );
    }

    #[gpui_kit::test]
    fn the_switchers_bots_item_shows_the_group_and_opens_no_screen(cx: &mut TestAppContext) {
        for (spaces, width, scale, keys) in [
            (true, 1280., 0.8, "down down down enter"),
            (false, 720., 1.5, "down down enter"),
        ] {
            let space = spaces.then(|| Space::new("app".into(), std::env::temp_dir()));
            cx.executor().allow_parking();
            let (workspace, mut cx) = drawn_workspace(cx, space, width, scale);
            cx.update(|_, cx| {
                cx.set_reduce_motion(true);
                remote::load(None, None, false, cx);
            });
            let local = attach(
                &mut cx,
                &SavedMachine::this_machine(),
                &json!({"botDefinitions": true}),
            );
            let request = next_of(&mut cx, &local, "bot_list");
            local
                .send(&wire::bots(id(&request), &[bot(BOT, "Notes", "/srv")]))
                .unwrap();
            redraw_until(&mut cx, |cx| {
                cx.update(|_, cx| {
                    crate::features::bots::machine(LOCAL, cx)
                        .is_some_and(|machine| machine.bots.listed.is_some())
                })
            });
            assert_eq!(
                workspace.read_with(&cx, |ws, _| ws.tab_layout),
                TabLayout::Horizontal
            );
            click(&mut cx, "workspace-chip");
            cx.simulate_keystrokes(keys);
            redraw_until(&mut cx, |cx| drawn(cx, &format!("bot-{LOCAL}-{BOT}")));
            let group = cx.debug_bounds(sel(format!("bots-group-{LOCAL}"))).unwrap();
            assert!(group.left() >= px(0.) && group.right() <= px(width));
            workspace.read_with(&cx, |ws, _| {
                assert_eq!(ws.tab_layout, TabLayout::Vertical);
                assert!(ws.overlay.is_none(), "a screen opened");
            });
            let focused = cx.update(|window, cx| {
                workspace
                    .read(cx)
                    .bots
                    .focus_handle(&format!("group:{LOCAL}"), cx)
                    .is_focused(window)
            });
            assert!(focused, "the keyboard is on the group");
        }
    }

    /// Bot `bot`'s settings sheet of `target`, opened from its row's gear.
    fn open_sheet(cx: &mut VisualTestContext, target: &str, bot: &str) {
        let at = cx
            .debug_bounds(sel(format!("bot-{target}-{bot}")))
            .unwrap()
            .center();
        cx.simulate_mouse_move(at, None, Modifiers::none());
        click(cx, &format!("bot-settings-{target}-{bot}"));
        redraw_until(cx, |cx| drawn(cx, "bot-sheet"));
    }

    fn asking(cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn deletions(requests: Vec<Value>) -> usize {
        requests
            .iter()
            .filter(|request| request["type"] == "bot_delete")
            .count()
    }

    #[gpui_kit::test]
    fn a_bot_is_deleted_only_after_the_owner_confirms_and_its_row_goes(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botDelete": true}),
        );
        listed(
            &mut cx,
            &relay,
            STUDIO,
            &[bot(BOT, "Notes", "/srv"), bot(OTHER, "Other", "/srv")],
        );
        open_sheet(&mut cx, STUDIO, BOT);
        click(&mut cx, "bot-sheet-delete");
        redraw_until(&mut cx, asking);
        assert_eq!(deletions(drain(&mut cx, &relay)), 0, "asking sends nothing");
        cx.simulate_keystrokes("escape");
        redraw_until(&mut cx, |cx| !asking(cx));
        assert_eq!(
            deletions(drain(&mut cx, &relay)),
            0,
            "cancelling sends nothing"
        );
        assert!(drawn(&mut cx, &format!("bot-{STUDIO}-{BOT}")));

        click(&mut cx, "bot-sheet-delete");
        redraw_until(&mut cx, asking);
        cx.simulate_keystrokes("enter");
        let request = next_of(&mut cx, &relay, "bot_delete");
        assert_eq!(
            request,
            json!({"type": "bot_delete", "id": request["id"], "botId": BOT})
        );
        assert!(
            drawn(&mut cx, &format!("bot-{STUDIO}-{BOT}")),
            "the row waits for the server"
        );
        relay.send(&wire::bot_deleted(id(&request), BOT)).unwrap();
        let again = next_of(&mut cx, &relay, "bot_list");
        relay
            .send(&wire::bots(id(&again), &[bot(OTHER, "Other", "/srv")]))
            .unwrap();
        redraw_until(&mut cx, |cx| {
            !drawn(cx, &format!("bot-{STUDIO}-{BOT}"))
                && drawn(cx, &format!("bot-{STUDIO}-{OTHER}"))
                && !drawn(cx, "bot-sheet")
        });
    }

    #[gpui_kit::test]
    fn a_refused_deletion_keeps_the_bot_and_says_why(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botDelete": true}),
        );
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        open_sheet(&mut cx, STUDIO, BOT);
        click(&mut cx, "bot-sheet-delete");
        redraw_until(&mut cx, asking);
        cx.simulate_keystrokes("enter");
        let request = next_of(&mut cx, &relay, "bot_delete");
        redraw_until(&mut cx, |cx| !asking(cx));
        relay
            .send(&json!({"type": "error", "id": request["id"],
                "message": "a private bot assignment is being launched; try again once it has started"}))
            .unwrap();
        redraw_until(&mut cx, asking);
        assert!(drawn(&mut cx, &format!("bot-{STUDIO}-{BOT}")));
        assert_eq!(deletions(drain(&mut cx, &relay)), 0, "nothing is retried");
    }

    /// Confirm the deletion of `bot` from its sheet.
    fn confirm_deletion(cx: &mut VisualTestContext, target: &str, bot: &str) {
        open_sheet(cx, target, bot);
        redraw_until(cx, |cx| drawn(cx, "bot-sheet-delete"));
        click(cx, "bot-sheet-delete");
        redraw_until(cx, asking);
        cx.simulate_keystrokes("enter");
        redraw_until(cx, |cx| !asking(cx));
    }

    #[gpui_kit::test]
    fn a_lost_reply_then_a_reconnect_allows_a_new_delete(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let hello = json!({"botDefinitions": true, "botDelete": true});
        let relay = attach(&mut cx, &studio(), &hello);
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        confirm_deletion(&mut cx, STUDIO, BOT);
        next_of(&mut cx, &relay, "bot_delete");
        // The answer never comes: the machine is attached again, to a new
        // connection (the old end stays open, so only the reattach resets it).
        let _old = relay;
        let (desktop, relay) = ipc();
        cx.update(|_, cx| remote::reconnect(&studio().fingerprint, Some(desktop), &hello, cx));
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        confirm_deletion(&mut cx, STUDIO, BOT);
        let request = next_of(&mut cx, &relay, "bot_delete");
        assert_eq!(request["botId"], BOT);
        assert!(!asking(&mut cx), "nothing is refused");
    }

    #[gpui_kit::test]
    fn an_answer_that_is_not_a_deletion_ends_it_and_says_so(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botDelete": true}),
        );
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        for answer in [
            |request: &Value| json!({"type": "error", "id": request["id"]}),
            |request: &Value| wire::bot_deleted(id(request), OTHER),
        ] {
            confirm_deletion(&mut cx, STUDIO, BOT);
            let request = next_of(&mut cx, &relay, "bot_delete");
            relay.send(&answer(&request)).unwrap();
            redraw_until(&mut cx, asking);
            assert!(drawn(&mut cx, &format!("bot-{STUDIO}-{BOT}")));
            cx.simulate_keystrokes("escape");
            redraw_until(&mut cx, |cx| !asking(cx));
        }
        // Each one ended its deletion: a new one goes out.
        confirm_deletion(&mut cx, STUDIO, BOT);
        assert_eq!(deletions(drain(&mut cx, &relay)), 1);
    }

    #[gpui_kit::test]
    fn a_second_delete_while_one_waits_says_so(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botDelete": true}),
        );
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        confirm_deletion(&mut cx, STUDIO, BOT);
        next_of(&mut cx, &relay, "bot_delete");
        click(&mut cx, "bot-sheet-delete");
        redraw_until(&mut cx, asking);
        cx.simulate_keystrokes("enter");
        redraw_until(&mut cx, asking);
        assert_eq!(deletions(drain(&mut cx, &relay)), 0, "only one is sent");
    }

    #[gpui_kit::test]
    fn a_delete_the_machine_can_no_longer_take_shows_the_dialog(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botDelete": true}),
        );
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        open_sheet(&mut cx, STUDIO, BOT);
        click(&mut cx, "bot-sheet-delete");
        redraw_until(&mut cx, asking);
        // The connection goes away while the question is open.
        relay.finish();
        redraw_until(&mut cx, |cx| {
            cx.update(|_, cx| {
                crate::features::bots::machine(STUDIO, cx).is_some_and(|m| !m.delete_online())
            })
        });
        cx.simulate_keystrokes("enter");
        // The confirmation closes and the refusal takes its place.
        redraw_until(&mut cx, asking);
        assert_eq!(deletions(drain(&mut cx, &relay)), 0);
    }

    #[gpui_kit::test]
    fn a_server_without_bot_delete_offers_no_delete(cx: &mut TestAppContext) {
        let (_, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(&mut cx, &studio(), &json!({"botDefinitions": true}));
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        open_sheet(&mut cx, STUDIO, BOT);
        assert!(drawn(&mut cx, "bot-sheet-folder"));
        assert!(!drawn(&mut cx, "bot-sheet-delete"));
    }

    #[gpui_kit::test]
    fn the_bot_menu_deletes_through_the_same_confirmation(cx: &mut TestAppContext) {
        let (workspace, mut cx) = window(cx, std::env::temp_dir(), 1280., 1.);
        let relay = attach(
            &mut cx,
            &studio(),
            &json!({"botDefinitions": true, "botDelete": true}),
        );
        listed(&mut cx, &relay, STUDIO, &[bot(BOT, "Notes", "/srv")]);
        let key = (STUDIO.to_owned(), BOT.to_owned());
        let at = cx
            .debug_bounds(sel(format!("bot-{STUDIO}-{BOT}")))
            .unwrap()
            .center();
        cx.update(|window, cx| {
            workspace.update(cx, |ws, cx| ws.open_bot_menu(&key, at, window, cx))
        });
        cx.run_until_parked();
        // New assignment is unavailable here, so the first two items are
        // Bot settings and Delete bot.
        cx.simulate_keystrokes("down down enter");
        redraw_until(&mut cx, asking);
        assert_eq!(deletions(drain(&mut cx, &relay)), 0, "asking sends nothing");
        cx.simulate_keystrokes("escape");
        redraw_until(&mut cx, |cx| !asking(cx));
        assert_eq!(
            deletions(drain(&mut cx, &relay)),
            0,
            "cancelling sends nothing"
        );
    }
}
