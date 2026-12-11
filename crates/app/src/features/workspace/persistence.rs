//! Session lookup, layout snapshots and debounced saving.

use super::*;

impl Workspace {
    pub(super) fn active_cwd(&self, cx: &App) -> PathBuf {
        self.focused_pane()
            .and_then(|id| self.panes.get(&id))
            .map(|pane| self.pane_cwd(pane, cx))
            .unwrap_or_else(|| self.root())
    }

    /// Where the focused pane's Git runs when its agent follows another
    /// machine's session: there (`Ok`, its session's folder), when that
    /// machine's server runs it, else why not (`Err`, today's
    /// conversation-only reason); `None` for an agent of this computer. A
    /// folder of that machine picked for the tab replaces its own there
    /// ([`Self::tab_remote_root`]).
    pub(super) fn focused_remote_git(
        &self,
        cx: &App,
    ) -> Option<Result<crate::features::git::Folder, String>> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        // A diff or file of a machine's folder, or a shell there, keeps Git
        // on that machine while it is still in the list (once removed,
        // nothing asks it) and its server runs git (a diff's always does).
        if let Some(folder) = pane.machine_folder(cx) {
            let machine = folder.machine()?;
            return match crate::features::remote::offers_exec(machine, cx)? {
                true => Some(Ok(self.tab_remote_root(folder))),
                false => Some(Err(crate::features::remote::conversation_only(
                    machine.name(),
                ))),
            };
        }
        let at = pane.session.as_ref()?.read(cx).remote_session()?;
        Some(
            crate::features::remote::session_folder(at, cx)
                .map(|folder| self.tab_remote_root(folder))
                .ok_or_else(|| crate::features::remote::conversation_only(&at.machine_name)),
        )
    }

    /// `folder`, the shown tab's own on another machine, or the folder of
    /// that machine picked for the tab in its explorer instead, when one was
    /// ([`Self::browse_focused_machine`]).
    fn tab_remote_root(
        &self,
        folder: crate::features::git::Folder,
    ) -> crate::features::git::Folder {
        self.tab()
            .and_then(|tab| self.tab_remote_roots.get(&tab.id))
            .filter(|picked| match (picked.machine(), folder.machine()) {
                (Some(picked), Some(own)) => picked.is(own),
                _ => false,
            })
            .cloned()
            .unwrap_or(folder)
    }

    /// The other machine the focused pane works on (its key), while it is
    /// in the list: its agent's session's, its shell's, or the one its diff
    /// or file is of; `None` for a pane of this computer.
    pub(super) fn focused_machine(&self, cx: &App) -> Option<String> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        let relay = pane.terminal_view().and_then(|view| {
            let (machine, _) = view.read(cx).relay_terminal()?;
            Some(machine.to_string())
        });
        let fingerprint = match relay {
            Some(fingerprint) => fingerprint,
            None => match pane.machine_folder(cx) {
                Some(folder) => folder.machine()?.fingerprint().to_string(),
                None => pane
                    .session
                    .as_ref()?
                    .read(cx)
                    .remote_session()?
                    .machine
                    .clone(),
            },
        };
        crate::features::remote::get(cx)?
            .machines()
            .iter()
            .any(|machine| machine.saved.fingerprint == fingerprint)
            .then_some(fingerprint)
    }

    /// The folder on another machine the focused pane's Files list: its
    /// session's folder there, or for a diff or file of that machine's
    /// pane, its tab's session's folder there (as the tab shows them: a
    /// diff's repository root doesn't re-root them), else the folder it was
    /// opened from, while that machine is in the list and its server reads
    /// files; `None` otherwise. A folder of that machine picked for the tab
    /// replaces those ([`Self::tab_remote_root`]).
    pub(super) fn focused_remote_files(&self, cx: &App) -> Option<crate::features::git::Folder> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        if let Some(folder) = pane.machine_folder(cx) {
            let machine = folder.machine()?;
            if crate::features::remote::offers_files(machine, cx) != Some(true) {
                return None;
            }
            let tabs = self
                .shown_session()
                .and_then(|session| {
                    let at = session.read(cx).remote_session()?;
                    crate::features::remote::files_folder(at, cx)
                })
                .filter(|tabs| tabs.machine().is_some_and(|there| there.is(machine)));
            return Some(self.tab_remote_root(tabs.unwrap_or(folder)));
        }
        let at = pane.session.as_ref()?.read(cx).remote_session()?;
        crate::features::remote::files_folder(at, cx).map(|folder| self.tab_remote_root(folder))
    }

    /// Where the focused pane's Memory reads Engram on another machine: its
    /// session's folder there, or for a diff, file or shell of a machine's pane,
    /// its tab's session's folder on that machine (else the folder it was
    /// opened from), as its Files do ([`Self::focused_remote_files`]), while
    /// that machine is in the list and its server reads its Engram; `None`
    /// otherwise.
    pub(super) fn focused_remote_memory(&self, cx: &App) -> Option<crate::features::git::Folder> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        if let Some(folder) = pane.machine_folder(cx) {
            let machine = folder.machine()?;
            if crate::features::remote::offers_engram(machine, cx) != Some(true) {
                return None;
            }
            let tabs = self
                .shown_session()
                .and_then(|session| {
                    let at = session.read(cx).remote_session()?;
                    crate::features::remote::engram_folder(at, cx)
                })
                .filter(|tabs| tabs.machine().is_some_and(|there| there.is(machine)));
            return Some(tabs.unwrap_or(folder));
        }
        let at = pane.session.as_ref()?.read(cx).remote_session()?;
        crate::features::remote::engram_folder(at, cx)
    }

    /// Where the docked Memory reads for a machine picked in its picker
    /// (its key; `None`: this computer, the root here): the shown tab's
    /// session folder when the tab follows one of that machine's sessions
    /// (the focused pane's first, as the focus rule reads it), else the
    /// first folder the machine listed; with the second value `false`, the
    /// machine's home, with no project of its own to read. `None` once that
    /// machine is no longer listed as reading its Engram.
    pub(super) fn picked_memory_folder(
        &self,
        machine: Option<&str>,
        cx: &App,
    ) -> Option<(crate::features::git::Folder, bool)> {
        let Some(fingerprint) = machine else {
            return Some((crate::features::git::Folder::here(self.root()), true));
        };
        let machine = crate::features::remote::engram_machines(cx)
            .into_iter()
            .find(|machine| machine.fingerprint == fingerprint)?;
        let on = |folder: &crate::features::git::Folder| {
            folder
                .machine()
                .is_some_and(|there| there.is(&machine.runner))
        };
        let tabs = self.focused_remote_memory(cx).filter(on).or_else(|| {
            let at = self.shown_session()?.read(cx).remote_session()?;
            crate::features::remote::engram_folder(at, cx).filter(on)
        });
        Some(match tabs.or(machine.folder) {
            Some(folder) => (folder, true),
            None => (crate::features::git::Folder::on(machine.runner, "~"), false),
        })
    }

    /// The repository the docked Git history reads: the focused remote
    /// tab's, on its machine, when that machine runs git; else the
    /// workspace's root here.
    pub(super) fn history_folder(&self, cx: &App) -> crate::features::git::Folder {
        match self.focused_remote_git(cx) {
            Some(Ok(folder)) => folder,
            _ => crate::features::git::Folder::here(self.root()),
        }
    }

    /// The agent the screens act on: the focused pane's, else the first agent
    /// in the tab, else any in the workspace.
    pub(super) fn active_session(&self) -> Option<Entity<SessionView>> {
        let session = |id: &PaneId| self.panes.get(id).and_then(|p| p.session.clone());
        self.tab()?;
        self.shown_session().or_else(|| {
            // Unbuilt tabs have no panes, so they are skipped.
            self.space()?
                .tabs
                .iter()
                .flat_map(|t| t.leaves())
                .find_map(|id| session(&id))
        })
    }

    /// The shown tab's agent: its focused pane's, else its first.
    fn shown_session(&self) -> Option<Entity<SessionView>> {
        let session = |id: &PaneId| self.panes.get(id).and_then(|p| p.session.clone());
        let tab = self.tab()?;
        tab.focused()
            .and_then(|id| session(&id))
            .or_else(|| tab.leaves().iter().find_map(session))
    }

    /// The shown tab's agent is at work: the theme's scene holds still.
    pub fn scene_working(&self, cx: &App) -> bool {
        self.shown_session()
            .is_some_and(|session| session.read(cx).scene_working())
    }

    /// What the theme's scene reads of the shown tab's conversation
    /// (`g.app`); the defaults when the tab has no agent.
    pub fn scene_app(&self, cx: &App) -> crate::shared::backdrop::AppState {
        self.shown_session()
            .map(|session| session.read(cx).scene_app())
            .unwrap_or_default()
    }

    /// Build the current workspace's first unbuilt tab holding an agent when
    /// no built tab has one, so [`Self::active_session`] finds it.
    pub(super) fn ensure_agent_built(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_session().is_some() {
            return;
        }
        let unbuilt = self.space().and_then(|space| {
            space.tabs.iter().position(|tab| {
                tab.state.unbuilt().is_some_and(|saved| {
                    saved
                        .layout
                        .leaves()
                        .iter()
                        .any(|pane| pane.kind == PaneKind::Agent)
                })
            })
        });
        if let Some(index) = unbuilt {
            self.ensure_tab_built(self.current, index, window, cx);
        }
    }

    /// Build and start [`Self::active_session`]'s backend when a screen opens
    /// on it: it can sit in a tab not shown, or not built, yet (when the shown
    /// tab has no agent).
    pub(super) fn start_active_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_agent_built(window, cx);
        if let Some(session) = self.active_session() {
            session.update(cx, |s, cx| s.ensure_started(window, cx));
        }
    }

    pub(super) fn sessions(&self) -> Vec<Entity<SessionView>> {
        self.panes
            .values()
            .filter_map(|p| p.session.clone())
            .collect()
    }

    // ── Persistence ─────────────────────────────────────────────────────────

    pub(super) fn saved_pane(&self, id: PaneId, cx: &App) -> Option<SavedPane> {
        let pane = self.panes.get(&id)?;
        // A browser stage lives only here; a relay shell is the relay's
        // to keep, and another machine's diff that machine's to read. None
        // becomes a saved pane (including close/undo).
        if pane.item.kind == PaneKind::Browser
            || pane
                .terminal_view()
                .is_some_and(|view| view.read(cx).is_remote())
            || pane.machine_folder(cx).is_some()
        {
            return None;
        }
        // Another machine's session is that machine's to keep.
        if pane
            .session
            .as_ref()
            .is_some_and(|s| s.read(cx).is_remote())
        {
            return None;
        }
        Some(SavedPane {
            kind: pane.item.kind,
            cwd: self.pane_cwd(pane, cx),
            path: pane.path.clone(),
            // A canvas keeps its floating agent's conversation.
            session: match &pane.session {
                Some(session) => session.read(cx).session_file(),
                None if pane.item.kind == PaneKind::Canvas => pane.session_file.clone(),
                None => None,
            },
            title: pane
                .session
                .as_ref()
                .and_then(|session| session.read(cx).named_title()),
            served: pane
                .session
                .as_ref()
                .and_then(|session| session.read(cx).served().map(str::to_string)),
        })
    }

    pub(super) fn snapshot(&self, cx: &App) -> SavedState {
        let workspaces = self
            .spaces
            .iter()
            .map(|space| {
                let mut tabs = Vec::new();
                let mut active_tab = 0;
                for (i, tab) in space.tabs.iter().enumerate() {
                    if let Some(saved) =
                        saved_tab(tab, self.tab_stamps(tab.id), |id| self.saved_pane(id, cx))
                    {
                        if i <= space.active {
                            active_tab = tabs.len();
                        }
                        tabs.push(saved);
                    }
                }
                SavedWorkspace {
                    name: space.name.clone(),
                    root: space.root.clone(),
                    tabs,
                    active_tab,
                    last_active: space.last_active,
                    badge: space.badge,
                    sidebar_expanded: space.sidebar_expanded,
                }
            })
            .collect();
        SavedState {
            version: workspaces::VERSION,
            current: self.current,
            workspaces,
            sidebar: self.sidebar_visible,
            tab_layout: self.tab_layout,
            tabs_sidebar_width: self.tabs_sidebar_width,
            files_sidebar_width: self.files_sidebar_width,
            sidebar_compact: self.sidebar_compact,
            tabs_sidebar_hidden: self.tabs_sidebar_hidden,
            presentation: Some(self.presentation_snapshot(cx)),
            recent_folders: self.recent_folders.clone(),
        }
    }

    /// A language chosen later: the tab search keeps the prompt it was made
    /// with until it is given the new one, and every title is read again.
    pub(super) fn refresh_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = language::text(cx, "workspace.tabs.search_placeholder");
        self.tab_search.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx)
        });
        self.refresh_titles(cx);
        cx.notify();
    }

    /// Re-renders when a pane's title or busy state changed, and saves a
    /// new title, so a tab restored later shows it.
    pub(super) fn refresh_titles(&mut self, cx: &mut Context<Self>) {
        let (mut changed, mut renamed) = (false, false);
        for pane in self.panes.values_mut() {
            let before = pane.title.clone();
            changed |= pane.sync_chrome(cx);
            renamed |= pane.title != before;
        }
        if renamed {
            self.schedule_save(cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn save_now(&mut self, cx: &App) {
        self.save_task = None;
        if let Err(err) = workspaces::save(&self.snapshot(cx)) {
            eprintln!("gentle-shell-gpui: could not save workspaces: {err}");
        }
    }

    /// Save soon, at most once per half second.
    pub(super) fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.save_task.is_some() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |this, cx| this.save_now(cx));
        }));
    }

    // ── Actions ─────────────────────────────────────────────────────────────
}

/// One tab as saved. A tab that was never built is written back exactly as
/// it was restored; a built one is described from its live panes (`pane`),
/// dropping those that can't be described.
fn saved_tab(
    tab: &Tab,
    stamps: workspaces::TabStamps,
    pane: impl Fn(PaneId) -> Option<SavedPane>,
) -> Option<SavedTab> {
    let (tree, focused) = match &tab.state {
        TabState::Unbuilt(saved) => {
            return Some(SavedTab {
                stamps,
                pinned: tab.pinned,
                ..saved.clone()
            });
        }
        TabState::Built { tree, focused, .. } => (tree, *focused),
    };
    let kept: Vec<PaneId> = tree
        .leaves()
        .into_iter()
        .filter(|id| pane(*id).is_some())
        .collect();
    Some(SavedTab {
        stamps,
        pinned: tab.pinned,
        layout: tree.filter_map(&mut |id| pane(*id))?,
        focused: kept.iter().position(|id| *id == focused).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{PaneKind, PaneTree, SavedPane, SavedTab, Tab, TabState, saved_tab};
    use crate::shared::pane::SplitAxis;

    fn pane(kind: PaneKind, folder: &str) -> SavedPane {
        SavedPane {
            kind,
            cwd: PathBuf::from(folder),
            path: None,
            session: None,
            title: None,
            served: None,
        }
    }

    fn unbuilt(id: usize, pinned: bool) -> Tab {
        Tab {
            id,
            pinned,
            state: TabState::Unbuilt(SavedTab {
                stamps: Default::default(),
                layout: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.3,
                    first: Box::new(PaneTree::Leaf(pane(PaneKind::Agent, "/a"))),
                    second: Box::new(PaneTree::Leaf(pane(PaneKind::Terminal, "/b"))),
                },
                pinned,
                focused: 1,
            }),
        }
    }

    /// A tab never shown is written back as restored, even though no live
    /// pane can describe it.
    #[test]
    fn an_unbuilt_tab_is_saved_unchanged() {
        let tab = unbuilt(1, false);
        let expected = tab.state.unbuilt().cloned();
        assert_eq!(saved_tab(&tab, Default::default(), |_| None), expected);
    }

    /// Pinning an unbuilt tab (the only thing that can change it) is kept
    /// and nothing else moves.
    #[test]
    fn pinning_an_unbuilt_tab_changes_only_its_pin() {
        let mut tab = unbuilt(1, false);
        let before = tab.state.unbuilt().cloned().unwrap();
        tab.pinned = true;
        let saved = saved_tab(&tab, Default::default(), |_| None).unwrap();
        assert!(saved.pinned);
        assert_eq!(saved.layout, before.layout);
        assert_eq!(saved.focused, before.focused);
    }

    /// A built tab is described from its live panes, as before: panes that
    /// can't be described are dropped and focus follows the kept ones.
    #[test]
    fn a_built_tab_is_saved_from_its_panes() {
        let tab = Tab {
            id: 2,
            pinned: true,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Split {
                    axis: SplitAxis::Vertical,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(10)),
                    second: Box::new(PaneTree::Split {
                        axis: SplitAxis::Vertical,
                        ratio: 0.5,
                        first: Box::new(PaneTree::Leaf(11)),
                        second: Box::new(PaneTree::Leaf(12)),
                    }),
                },
                focused: 12,
            },
        };
        let saved = saved_tab(&tab, Default::default(), |id| match id {
            10 => Some(pane(PaneKind::Agent, "/a")),
            11 => None,
            _ => Some(pane(PaneKind::Terminal, "/c")),
        })
        .unwrap();
        assert!(saved.pinned);
        assert_eq!(saved.layout.leaves().len(), 2);
        assert_eq!(saved.focused, 1);
    }
}
