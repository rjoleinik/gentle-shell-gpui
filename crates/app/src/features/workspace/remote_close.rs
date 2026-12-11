//! Closing a tab whose agent runs on another machine: ask, end it there, or
//! leave it running. A tab whose agent this app's own server runs, or a
//! server that offers the undo window, keeps its own close and is never
//! asked about. The answer can be remembered as Configuration's Remote row
//! (`gentle_core::remote_tab_close`, `remoteTabClose` in `settings.json`).

use std::cell::Cell;
use std::rc::Rc;

use gentle_core::remote_tab_close::RemoteTabClose;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;

use super::*;
use crate::shared::language;
use crate::shared::themes;

/// The choice in force.
pub(super) struct Choice(pub(super) RemoteTabClose);

impl Global for Choice {}

/// Read the saved choice.
pub fn init(cx: &mut App) {
    let saved = themes::store_path()
        .and_then(|path| themes::read_key(&path, RemoteTabClose::SETTINGS_KEY))
        .map(|value| RemoteTabClose::from_json(&value))
        .unwrap_or_default();
    cx.set_global(Choice(saved));
}

pub fn choice(cx: &App) -> RemoteTabClose {
    cx.try_global::<Choice>()
        .map_or_else(RemoteTabClose::default, |choice| choice.0)
}

/// Choose and save. Written at once (a click, a small file): background
/// writes could land out of order and keep an older choice.
pub fn set_choice(choice: RemoteTabClose, cx: &mut App) {
    cx.set_global(Choice(choice));
    let Some(path) = themes::store_path() else {
        return;
    };
    if let Err(err) = themes::write_key(&path, RemoteTabClose::SETTINGS_KEY, choice.to_json()) {
        eprintln!(
            "gentle-shell-gpui: could not save what closing another machine's tab does: {err}"
        );
    }
}

impl Workspace {
    /// Before closing tab `index`: ask how to close an agent that its
    /// machine wouldn't close on its own, or apply the remembered answer.
    /// True when a question was opened and the close waits for it.
    pub(super) fn ask_remote_close(
        &mut self,
        space: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((id, title, machine)) = self.remote_close_question(space, index, cx) else {
            return false;
        };
        match choice(cx) {
            RemoteTabClose::Ask => {
                self.ask_remote_close_question(space, id, title, machine, window, cx);
                true
            }
            answer => {
                self.settle_remote_close(space, index, answer, cx);
                false
            }
        }
    }

    /// The tab's agent that needs an answer, its tab's title and the machine
    /// it runs on: the first one when a tab holds more than one.
    fn remote_close_question(
        &self,
        space: usize,
        index: usize,
        cx: &App,
    ) -> Option<(usize, String, String)> {
        let tab = self.spaces.get(space)?.tabs.get(index)?;
        if !tab.is_built() {
            return None;
        }
        let (pane, machine) = tab.leaves().into_iter().find_map(|pane| {
            let agent = self.pane_agent(pane, cx)?;
            let agent = agent.read(cx);
            if !agent.close_needs_asking(cx) {
                return None;
            }
            Some((pane, agent.remote_machine()?.to_string()))
        })?;
        Some((tab.id, self.pane_title(pane).to_string(), machine))
    }

    /// Apply `answer` to every agent of the tab that needs one: leave it
    /// running there, or end it there.
    fn settle_remote_close(
        &mut self,
        space: usize,
        index: usize,
        answer: RemoteTabClose,
        cx: &mut App,
    ) {
        let Some(tab) = self.spaces.get(space).and_then(|s| s.tabs.get(index)) else {
            return;
        };
        let leaves = tab.leaves();
        for pane in leaves {
            let Some(agent) = self.pane_agent(pane, cx) else {
                continue;
            };
            if !agent.read(cx).close_needs_asking(cx) {
                continue;
            }
            agent.update(cx, |agent, _| match answer {
                RemoteTabClose::End => agent.end_on_close(),
                RemoteTabClose::Leave => agent.leave_running(),
                RemoteTabClose::Ask => {}
            });
        }
    }

    /// The person answered the question: remember it when asked, apply it,
    /// and go on closing the tab.
    pub(super) fn answer_remote_tab_close(
        &mut self,
        space: usize,
        id: usize,
        answer: RemoteTabClose,
        remember: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if remember && matches!(answer, RemoteTabClose::End | RemoteTabClose::Leave) {
            set_choice(answer, cx);
        }
        let Some(index) = self
            .spaces
            .get(space)
            .and_then(|s| s.tabs.iter().position(|tab| tab.id == id))
        else {
            return;
        };
        self.settle_remote_close(space, index, answer, cx);
        let leaves = self.spaces[space].tabs[index].leaves();
        let unsaved = self.unsaved_titles(leaves.clone(), cx);
        let busy = self.busy_titles(leaves, cx);
        self.close_tab_after_checks(space, index, unsaved, busy, window, cx);
    }

    /// "Close “<tab>”?" over the workspace: leave the agent running on its
    /// machine (the safe primary), end it there (destructive), or cancel.
    /// The checkbox remembers the answer for other machines.
    fn ask_remote_close_question(
        &mut self,
        space: usize,
        id: usize,
        title: String,
        machine: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remember = Rc::new(Cell::new(false));
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let title = language::text(cx, "workspace.remote_close.title").replace("{}", &title);
            let description =
                language::text(cx, "workspace.remote_close.why").replace("{}", &machine);
            let leave = language::text(cx, "workspace.remote_close.leave").replace("{}", &machine);
            let end = language::text(cx, "workspace.remote_close.end").replace("{}", &machine);
            let cancel = language::text(cx, "workspace.remote_close.cancel");
            let (leaving, ending) = (this.clone(), this.clone());
            let (leave_remember, end_remember) = (remember.clone(), remember.clone());
            alert
                .title(title)
                .description(description)
                .child(
                    div().pt_2().child(
                        Checkbox::new("remote-close-remember")
                            .small()
                            .checked(remember.get())
                            .label(language::text(cx, "workspace.remote_close.remember"))
                            .on_click({
                                let remember = remember.clone();
                                move |checked: &bool, window, _| {
                                    remember.set(*checked);
                                    window.refresh();
                                }
                            }),
                    ),
                )
                .child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, "workspace.remote_close.remember_hint")),
                )
                .footer(
                    DialogFooter::new()
                        .justify_center()
                        .child(
                            Button::new("remote-close-leave")
                                .primary()
                                .label(leave)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let remembered = leave_remember.get();
                                    let _ = leaving.update(cx, |this, cx| {
                                        this.answer_remote_tab_close(
                                            space,
                                            id,
                                            RemoteTabClose::Leave,
                                            remembered,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new("remote-close-end")
                                .danger()
                                .label(end)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let remembered = end_remember.get();
                                    let _ = ending.update(cx, |this, cx| {
                                        this.answer_remote_tab_close(
                                            space,
                                            id,
                                            RemoteTabClose::End,
                                            remembered,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .child(
                            Button::new("remote-close-cancel")
                                .label(cancel)
                                .on_click(move |_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }
}
