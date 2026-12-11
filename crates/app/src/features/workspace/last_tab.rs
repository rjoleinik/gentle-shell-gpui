//! Closing a workspace's last tab while other workspaces are open: the
//! workspace closes too or stays, as Configuration says ([`LastTabClose`],
//! `lastTabClose` in the app's `settings.json`). By default the user is
//! asked, with a way to remember the answer. The only workspace always stays.

use std::cell::Cell;

use gentle_core::workspaces::LastTabClose;
use gpui_kit::component::checkbox::Checkbox;

use super::*;
use crate::shared::language;
use crate::shared::themes;

/// The choice in force.
pub(super) struct Choice(pub(super) LastTabClose);

impl Global for Choice {}

/// Read the saved choice.
pub fn init(cx: &mut App) {
    let saved = themes::store_path()
        .and_then(|path| themes::read_key(&path, LastTabClose::SETTINGS_KEY))
        .map(|value| LastTabClose::from_json(&value))
        .unwrap_or_default();
    cx.set_global(Choice(saved));
}

pub fn choice(cx: &App) -> LastTabClose {
    cx.try_global::<Choice>()
        .map_or_else(LastTabClose::default, |choice| choice.0)
}

/// Choose and save. Written at once (a click, a small file): background
/// writes could land out of order and keep an older choice.
pub fn set_choice(choice: LastTabClose, cx: &mut App) {
    cx.set_global(Choice(choice));
    let Some(path) = themes::store_path() else {
        return;
    };
    if let Err(err) = themes::write_key(&path, LastTabClose::SETTINGS_KEY, choice.to_json()) {
        eprintln!("gentle-shell-gpui: could not save what closing the last tab does: {err}");
    }
}

/// What runs when the workspace stays, given its index by then.
type Keep = Rc<dyn Fn(&mut Workspace, usize, &mut Window, &mut Context<Workspace>)>;

impl Workspace {
    /// Workspace `space` just lost its last tab. With other workspaces open
    /// it closes too or stays, as chosen (asking by default); `keep` runs
    /// when it stays.
    pub(super) fn after_last_tab(
        &mut self,
        space: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        keep: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.spaces.len() < 2 {
            keep(self, space, window, cx);
            return;
        }
        match choice(cx) {
            LastTabClose::KeepOpen => keep(self, space, window, cx),
            LastTabClose::CloseWorkspace => self.close_emptied_workspace(space, window, cx),
            LastTabClose::Ask => self.ask_close_workspace(space, Rc::new(keep), window, cx),
        }
    }

    fn close_emptied_workspace(
        &mut self,
        space: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The tab's "click to reopen" notice would now bring back an older
        // close: the workspace's own closes go with it.
        window.remove_notification::<closed::Closed>(cx);
        self.delete_workspace(space, window, cx);
    }

    /// "Close the workspace too?": Close workspace, or Keep it open (also
    /// Esc), and Don't ask again to remember the answer.
    fn ask_close_workspace(
        &mut self,
        space: usize,
        keep: Keep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.spaces[space].name.clone();
        let title = format!(
            "{} \u{201c}{name}\u{201d}{}",
            language::text(cx, "workspace.last_tab.title.prefix"),
            language::text(cx, "workspace.last_tab.title.suffix")
        );
        let shows = self
            .previous_workspace(space)
            .filter(|_| space == self.current)
            .map(|previous| {
                format!(
                    " {} \u{201c}{}\u{201d}.",
                    language::text(cx, "workspace.last_tab.shows.prefix"),
                    self.spaces[previous].name
                )
            })
            .unwrap_or_default();
        let description = format!(
            "{}{shows} {}",
            language::text(cx, "workspace.last_tab.that_was"),
            language::text(cx, "workspace.last_tab.on_disk")
        );
        let remember = Rc::new(Cell::new(false));
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (close, kept, keep) = (this.clone(), this.clone(), keep.clone());
            let (close_name, kept_name) = (name.clone(), name.clone());
            let (tick, close_remember, kept_remember) =
                (remember.clone(), remember.clone(), remember.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .child(
                    div().pt_2().child(
                        Checkbox::new("close-workspace-remember")
                            .small()
                            .checked(remember.get())
                            .label(language::text(cx, "workspace.last_tab.remember"))
                            .on_click(move |checked: &bool, window, _| {
                                tick.set(*checked);
                                window.refresh();
                            }),
                    ),
                )
                .ok_text(language::text(
                    cx,
                    "settings.general.workspaces.choice_close_workspace",
                ))
                .cancel_text(language::text(
                    cx,
                    "settings.general.workspaces.choice_keep_open",
                ))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    if close_remember.get() {
                        set_choice(LastTabClose::CloseWorkspace, cx);
                    }
                    let _ = close.update(cx, |this, cx| {
                        // Only while it is still there, still empty and not
                        // the last one: the dialog may have stayed open.
                        if let Some(space) = this.workspace_named(&close_name)
                            && this.spaces[space].tabs.is_empty()
                            && this.spaces.len() > 1
                        {
                            this.close_emptied_workspace(space, window, cx);
                        }
                    });
                    true
                })
                .on_cancel(move |_, window, cx| {
                    if kept_remember.get() {
                        set_choice(LastTabClose::KeepOpen, cx);
                    }
                    let keep = keep.clone();
                    let _ = kept.update(cx, |this, cx| {
                        if let Some(space) = this.workspace_named(&kept_name) {
                            keep(this, space, window, cx);
                        }
                    });
                    true
                })
        });
    }

    /// Workspace names are unique: they find one again after its index moved.
    fn workspace_named(&self, name: &str) -> Option<usize> {
        self.spaces.iter().position(|space| space.name == name)
    }
}
