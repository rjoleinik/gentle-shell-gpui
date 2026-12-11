//! Closing panes safely: an agent that is working or waiting on you asks
//! first, and every pane or tab closed can be reopened where it was (most
//! recent first). Agents come back with their conversation, terminals in
//! their folder, files at their path.

use super::*;
use crate::shared::language;

/// How many closes can be undone.
pub(super) const KEEP: usize = 20;

/// A pane in a closed tab's layout: one still open, or one that closed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Slot {
    Open(PaneId),
    Closed(SavedPane),
    /// One that followed another machine's session: never saved, it comes
    /// back following that session again.
    Remote(crate::features::remote::SessionRef),
}

/// One close, to undo.
pub(super) struct Closed {
    /// The workspace it happened in, by index.
    pub(super) space: usize,
    /// The tab, by id, and where it sat among the tabs.
    pub(super) tab: usize,
    pub(super) index: usize,
    /// Pin state to restore when an entire tab is reopened.
    pinned: bool,
    /// The tab's layout just before the close.
    layout: PaneTree<Slot>,
    /// What the notice names.
    title: SharedString,
}

impl Closed {
    /// A tab closed without ever being built: all its panes come back from
    /// what was saved.
    pub(super) fn unbuilt(
        space: usize,
        tab: usize,
        index: usize,
        pinned: bool,
        saved: SavedTab,
        title: SharedString,
    ) -> Option<Self> {
        let layout = saved
            .layout
            .filter_map(&mut |pane: &SavedPane| Some(Slot::Closed(pane.clone())))?;
        Some(Self {
            space,
            tab,
            index,
            pinned,
            layout,
            title,
        })
    }
}

/// Where the single closed pane of a partial close sat.
#[derive(Clone, Copy)]
struct Placement {
    /// The sibling leaf it was split from (the nearest leaf of the sibling
    /// subtree at close time).
    neighbour: PaneId,
    axis: SplitAxis,
    /// Whether the pane was the first child (left or above) of its split.
    before: bool,
}

fn closed_placement(layout: &PaneTree<Slot>) -> Option<Placement> {
    fn nearest(sibling: &PaneTree<Slot>, closed_before: bool) -> Option<PaneId> {
        let leaves = sibling.leaves();
        let leaf = if closed_before {
            leaves.first()
        } else {
            leaves.last()
        }?;
        match leaf {
            Slot::Open(id) => Some(*id),
            Slot::Closed(_) | Slot::Remote(_) => None,
        }
    }
    fn walk(
        node: &PaneTree<Slot>,
        parent: Option<(&PaneTree<Slot>, SplitAxis, bool)>,
    ) -> Option<Placement> {
        match node {
            PaneTree::Leaf(Slot::Closed(_) | Slot::Remote(_)) => {
                let (sibling, axis, before) = parent?;
                Some(Placement {
                    neighbour: nearest(sibling, before)?,
                    axis,
                    before,
                })
            }
            PaneTree::Leaf(_) => None,
            PaneTree::Split {
                axis,
                first,
                second,
                ..
            } => walk(first, Some((second, *axis, true)))
                .or_else(|| walk(second, Some((first, *axis, false)))),
        }
    }
    walk(layout, None)
}

impl Workspace {
    /// Remember that `closing` (all of tab `index`'s panes, or some) are
    /// about to close. Panes that can't be described again aren't kept.
    pub(super) fn remember_close(
        &mut self,
        space: usize,
        index: usize,
        closing: &[PaneId],
        cx: &App,
    ) {
        let Some(tab) = self.spaces.get(space).and_then(|s| s.tabs.get(index)) else {
            return;
        };
        let Some(tree) = tab.built_tree() else {
            return;
        };
        let layout = tree.filter_map(&mut |id: &PaneId| {
            if closing.contains(id) {
                self.saved_pane(*id, cx)
                    .map(Slot::Closed)
                    .or_else(|| self.closed_remote(*id, cx))
            } else {
                Some(Slot::Open(*id))
            }
        });
        let Some(layout) = layout else { return };
        if !layout
            .leaves()
            .iter()
            .any(|s| matches!(s, Slot::Closed(_) | Slot::Remote(_)))
        {
            return;
        }
        let title = match closing {
            [one] => self.pane_title(*one),
            _ => SharedString::from(format!(
                "{} {}",
                closing.len(),
                language::text(cx, "workspace.tabs.panes")
            )),
        };
        let closed = Closed {
            space,
            tab: tab.id,
            index,
            pinned: tab.pinned,
            layout,
            title,
        };
        if self.closed.len() == KEEP {
            self.closed.remove(0);
        }
        self.closed.push(closed);
    }

    /// The slot of closing pane `id` when it follows another machine's
    /// session, which [`Self::saved_pane`] leaves out.
    fn closed_remote(&self, id: PaneId, cx: &App) -> Option<Slot> {
        let session = self.panes.get(&id)?.session.as_ref()?.read(cx);
        session.remote_session().cloned().map(Slot::Remote)
    }

    /// The window just closed something: say so, with a way back.
    pub(super) fn announce_close(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closed) = self.closed.last() else {
            return;
        };
        let weak = cx.entity().downgrade();
        let note = Notification::info(format!(
            "{} \u{201c}{}\u{201d}. {}.",
            language::text(cx, "workspace.closed.prefix"),
            closed.title.trim_end_matches(" •"),
            ui::with_action_keys(
                &language::text(cx, "workspace.closed.reopen"),
                &ReopenClosed,
                None,
                cx
            )
        ))
        .id::<Closed>()
        .on_click(move |_, window, cx| {
            // The click runs inside the notice's own update; reopening
            // removes that notice, which reads it, so wait for the update to
            // end (reading it now panics and aborts the app).
            let weak = weak.clone();
            window.defer(cx, move |window, cx| {
                let _ = weak.update(cx, |this, cx| this.reopen_closed(window, cx));
            });
        });
        window.push_notification(note, cx);
    }

    /// Bring back the last thing closed, where it was.
    pub(super) fn reopen_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closed) = self.closed.pop() else {
            return;
        };
        // Its notice (if still up) would now point at the close before it.
        window.remove_notification::<Closed>(cx);
        let space = closed.space;
        let Some(target) = self.spaces.get(space) else {
            return;
        };
        let existing = target.tabs.iter().position(|tab| tab.id == closed.tab);
        // Only a built tab can have a close record for part of its layout.
        if existing.is_some_and(|index| !target.tabs[index].is_built()) {
            return;
        }

        // Every successful restore is kept in the layout or attached beside
        // the surviving tab's focus. If none succeeds, there is nothing to show.
        let mut reopened = Vec::new();
        // A pane left open counts only while it is still in that tab: it
        // may have moved to another one since (dragged, unsplit).
        let tree = closed.layout.filter_map(&mut |slot| match slot {
            Slot::Open(id) => existing
                .is_some_and(|index| self.spaces[space].tabs[index].state.contains(id))
                .then_some(*id),
            Slot::Closed(saved) => {
                let id = self.restore_pane_in_space(space, saved, window, cx)?;
                reopened.push(id);
                Some(id)
            }
            Slot::Remote(at) => {
                let root = self.spaces[space].root.clone();
                let at = at.clone();
                let session = cx.new(|cx| SessionView::new_remote(root.clone(), at, window, cx));
                let id = self.agent_pane(session, root, None, window, cx);
                reopened.push(id);
                Some(id)
            }
        });
        let (Some(tree), Some(&focused)) = (tree, reopened.first()) else {
            return;
        };

        let index = match existing {
            Some(index) => {
                let still_open = closed.layout.filter_map(&mut |slot| match slot {
                    Slot::Open(id) => Some(*id),
                    Slot::Closed(_) | Slot::Remote(_) => None,
                });
                let focused_id = self.spaces[space].tabs[index].focused();
                // Measure the closed pane's own tab, which may not be the one
                // on screen. Read before borrowing the tab mutably below.
                let sizes = self.spaces[space].tabs[index]
                    .built_tree()
                    .map(|tree| self.tree_pane_sizes(tree, window))
                    .unwrap_or_default();
                // The saved layout comes back as is only while every pane in it
                // keeps the minimum size; the window may have shrunk since.
                let layout_fits = self
                    .tree_pane_sizes(&tree, window)
                    .iter()
                    .all(|(_, w, h)| *w >= MIN_PANE_WIDTH && *h >= MIN_PANE_HEIGHT);
                let placement_plan = if reopened.len() == 1 {
                    closed_placement(&closed.layout).and_then(|placement| {
                        let room = sizes
                            .iter()
                            .find(|(id, ..)| *id == placement.neighbour)
                            .is_none_or(|(_, w, h)| fits_split(placement.axis, *w, *h));
                        room.then_some(placement)
                    })
                } else {
                    None
                };
                let mut own_tabs = false;
                let tab = &mut self.spaces[space].tabs[index];
                if let TabState::Built { tree: live, .. } = &mut tab.state {
                    if layout_fits && still_open.as_ref() == Some(live) {
                        // The tab is as the close left it: rebuild its layout exactly.
                        *live = tree;
                    } else if let Some(placement) =
                        placement_plan.filter(|p| live.contains(&p.neighbour))
                    {
                        // The tab changed since: a single closed pane comes back
                        // split from the neighbour it was split from, on its own
                        // axis and side, when that neighbour still has room.
                        live.insert(
                            &placement.neighbour,
                            reopened[0],
                            placement.axis,
                            placement.before,
                        );
                    } else {
                        // Otherwise the panes come back beside the surviving
                        // focus, or as tabs of their own when it has no room.
                        let beside = focused_id
                            .filter(|id| live.contains(id))
                            .unwrap_or_else(|| live.leaves()[0]);
                        let room = sizes
                            .iter()
                            .find(|(id, ..)| *id == beside)
                            .is_none_or(|(_, w, h)| fits_split(SplitAxis::Horizontal, *w, *h));
                        if room {
                            for &id in &reopened {
                                live.split(&beside, id, SplitAxis::Horizontal);
                            }
                        } else {
                            own_tabs = true;
                        }
                    }
                }
                if own_tabs {
                    // Each pane becomes a tab in the closed tab's workspace;
                    // the first one (holding the focus) is the one shown.
                    let first = self.spaces[space].tabs.len();
                    for &id in &reopened {
                        let tab_id = self.alloc_id();
                        self.spaces[space].tabs.push(Tab {
                            id: tab_id,
                            pinned: false,
                            state: TabState::Built {
                                zoomed: false,
                                tree: PaneTree::Leaf(id),
                                focused: id,
                            },
                        });
                    }
                    first
                } else {
                    index
                }
            }
            // The whole tab closed: it comes back where it sat.
            None => {
                let id = self.alloc_id();
                let tabs = &mut self.spaces[space].tabs;
                let boundary = tabs.iter().take_while(|tab| tab.pinned).count();
                let index = if closed.pinned {
                    closed.index.min(boundary)
                } else {
                    closed.index.max(boundary).min(tabs.len())
                };
                tabs.insert(
                    index,
                    Tab {
                        id,
                        pinned: closed.pinned,
                        state: TabState::Built {
                            tree,
                            focused,
                            zoomed: false,
                        },
                    },
                );
                index
            }
        };
        self.spaces[space].tabs[index].state.set_focused(focused);
        if space != self.current {
            // Select the restored tab before switching so ordinary switching
            // neither builds an unrelated tab nor fills an empty workspace.
            self.spaces[space].active = index;
            self.switch_workspace(space, window, cx);
        } else {
            self.activate(index, window, cx);
        }
    }

    /// Workspace `index` is gone: its closes can't come back, and the ones
    /// after it moved down.
    pub(super) fn forget_closed_in(&mut self, index: usize) {
        self.closed.retain(|c| c.space != index);
        for closed in &mut self.closed {
            if closed.space > index {
                closed.space -= 1;
            }
        }
    }
}

/// What reopens, as the close question names it: the keys bound to Reopen
/// closed pane right now, else its palette command.
pub(super) fn reopen_keys(cx: &App) -> SharedString {
    ui::action_keys(&ReopenClosed, None, cx)
        .unwrap_or_else(|| language::text(cx, "workspace.closed.palette_command").into())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::input::InputState;
    use gpui_kit::{App, AppContext as _, Task, TestAppContext, Window, WindowOptions, px, size};

    use super::super::tab_panel::tests::with_workspace;
    use super::{
        Closed, DevicePanel, Invisible, Music, Notices, Pane, PaneFactories, PaneItem, PaneKind,
        PaneTree, SavedPane, SavedTab, Slot, Space, SplitAxis, Tab, TabLayout, TabState, Workspace,
        closed_placement,
    };
    use crate::shared::pane::PaneId;

    fn exercise_reopen(cx: &mut TestAppContext, missing_file: bool) {
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let builds = Rc::new(RefCell::new(Vec::new()));
        let recorded = builds.clone();
        let terminal = move |cwd, _window: &mut Window, cx: &mut App| {
            recorded.borrow_mut().push(cwd);
            PaneItem {
                kind: PaneKind::Terminal,
                view: cx.new(|_| Invisible).into(),
                focus: cx.focus_handle(),
                title: Rc::new(|_| "Terminal".into()),
                unsaved: None,
            }
        };
        let saved = |kind, cwd, path| SavedTab {
            stamps: Default::default(),
            layout: PaneTree::Leaf(SavedPane {
                kind,
                cwd,
                path,
                session: None,
                title: None,
                served: None,
            }),
            pinned: false,
            focused: 0,
        };
        let (handle, _) = cx
            .update(|cx| {
                cx.set_global(PaneFactories {
                    terminal: Some(Rc::new(terminal)),
                    ..Default::default()
                });
                // The app's root, so the notice of a folder that's gone shows.
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    let view = cx.new(|_| Invisible);
                    cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
                })
            })
            .unwrap();
        cx.update(|cx| {
            handle.update(cx, |_, window, cx| {
                let mut source = Space::new("Source".into(), root.join("source"));
                source.tabs.push(Tab {
                    id: 1,
                    pinned: false,
                    state: TabState::Built {
                        zoomed: false,
                        tree: PaneTree::Leaf(1),
                        focused: 1,
                    },
                });
                let mut target = Space::new("Target".into(), root.clone());
                if !missing_file {
                    target.tabs.push(Tab {
                        id: 2,
                        pinned: false,
                        state: TabState::Unbuilt(saved(PaneKind::Terminal, root.clone(), None)),
                    });
                }
                let description = if missing_file {
                    saved(PaneKind::File, root.clone(), Some(root.join("deleted.txt")))
                } else {
                    let mut tab = saved(PaneKind::Terminal, root.join("deleted-cwd"), None);
                    tab.layout = PaneTree::Split {
                        axis: super::SplitAxis::Horizontal,
                        ratio: 0.5,
                        first: Box::new(tab.layout),
                        second: Box::new(
                            saved(PaneKind::File, root.clone(), Some(root.join("deleted.txt")))
                                .layout,
                        ),
                    };
                    tab
                };
                let closed = Closed::unbuilt(1, 3, 1, false, description, "Closed".into()).unwrap();
                // Drive the real reopen operation without startup, persistence or a real PTY.
                let workspace = cx.new(|cx| Workspace {
                    spaces: vec![source, target],
                    current: 0,
                    panes: HashMap::new(),
                    next_id: 3,
                    tab_stamps: HashMap::new(),
                    last_stamp: 0,
                    overlay: None,
                    floating_terminal: None,
                    web_shown: Default::default(),
                    sidebar: None,
                    sidebar_cwd: None,
                    sidebar_memory_active: false,
                    sidebar_memory: None,
                    sidebar_agents_active: false,
                    sidebar_agents: None,
                    sidebar_history_active: false,
                    sidebar_history: None,
                    sidebar_visible: false,
                    layout_profiles: crate::features::workspaces::LayoutProfiles::from_saved(
                        &crate::features::workspaces::SavedState {
                            version: 1,
                            ..Default::default()
                        },
                    ),
                    tab_layout: TabLayout::Horizontal,
                    tabs_sidebar_motion: Default::default(),
                    files_sidebar_motion: Default::default(),
                    tabs_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                    files_sidebar_width: gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH,
                    sidebar_compact: false,
                    tabs_sidebar_hidden: false,
                    badge_picker: None,
                    bots: Default::default(),
                    open_menu: None,
                    workspace_rename: None,
                    tab_selection: None,
                    tab_search: cx.new(|cx| InputState::new(window, cx)),
                    save_task: Some(Task::ready(())),
                    _title_poll: Task::ready(()),
                    _lifecycle: Vec::new(),
                    shell_check: Default::default(),
                    notices: cx.new(|_| Notices::default()),
                    renaming: None,
                    surge: None,
                    surge_runs: 0,
                    _surge_end: None,
                    stages: Vec::new(),
                    next_stage: 1,
                    opened_outside: Default::default(),
                    canvas_outside: Default::default(),
                    browser_dock_drag: None,
                    browser_dock_room: Default::default(),
                    resume_welcome: None,
                    drop_hint: None,
                    pane_mode: false,
                    pane_mode_focus: cx.focus_handle(),
                    leader: None,
                    selected_machine: None,
                    tab_remote_roots: HashMap::new(),
                    which_key: None,
                    tab_list: crate::features::workspace::sidebars::TabList::new(cx),
                    closed: vec![closed],
                    recent_folders: Vec::new(),
                    music: cx.new(|cx| Music::new(window, cx)),
                    devices: cx.new(DevicePanel::new),
                    focus: cx.focus_handle(),
                    right_sidebar_focus: cx.focus_handle(),
                });
                workspace.update(cx, |workspace, cx| workspace.reopen_closed(window, cx));
                let notices = window.notifications(cx).len();
                let workspace = workspace.read(cx);
                assert_eq!(workspace.spaces[0].active, 0);
                if missing_file {
                    assert_eq!(workspace.current, 0);
                    assert_eq!(workspace.tab().unwrap().id, 1);
                    assert!(workspace.spaces[1].tabs.is_empty());
                    assert!(workspace.panes.is_empty());
                    assert!(builds.borrow().is_empty());
                } else {
                    assert_eq!(workspace.current, 1);
                    assert_eq!(workspace.space().unwrap().active, 1);
                    assert!(!workspace.space().unwrap().tabs[0].is_built());
                    assert_eq!(workspace.panes.len(), 1);
                    // Its folder is gone: the terminal opens in the
                    // workspace's, says so, and is still saved with its own.
                    assert_eq!(*builds.borrow(), std::slice::from_ref(&root));
                    assert_eq!(notices, 1);
                    let pane = workspace.panes.values().next().unwrap();
                    assert_eq!(pane.cwd, root.join("deleted-cwd"));
                }
            })
        })
        .unwrap();
    }

    #[gpui::test]
    fn cross_workspace_reopen_builds_only_the_requested_tab(cx: &mut TestAppContext) {
        exercise_reopen(cx, false);
    }

    #[gpui::test]
    fn cross_workspace_reopen_of_deleted_file_leaves_current_tab_shown(cx: &mut TestAppContext) {
        exercise_reopen(cx, true);
    }

    fn inert_pane(root: &std::path::Path, kind: PaneKind, cx: &mut App) -> Pane {
        Pane {
            item: PaneItem {
                kind,
                view: cx.new(|_| Invisible).into(),
                focus: cx.focus_handle(),
                title: Rc::new(|_| "Pane".into()),
                unsaved: None,
            },
            session: None,
            cwd: root.to_path_buf(),
            path: None,
            session_file: None,
            conversation: 0,
            title: "Pane".into(),
            running: false,
            needs_you: false,
            todo: None,
            _subscriptions: Vec::new(),
        }
    }

    /// Reopen a pane whose tab survived but changed, beside the surviving
    /// focus. A window too narrow for the focus to halve must open the pane
    /// as its own tab; one with room must restore it beside, as before.
    fn exercise_reopen_beside(cx: &mut TestAppContext, small: bool) {
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-beside-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        // The tab changed since the close: two panes now where the close
        // recorded one still-open pane beside the closed one.
        let mut source = Space::new("Source".into(), root.clone());
        source.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(1)),
                    second: Box::new(PaneTree::Leaf(3)),
                },
                focused: 1,
            },
        });

        with_workspace(cx, vec![source], 0, move |ws, window, cx| {
            if small {
                window.resize(size(px(400.), px(600.)));
                window.bounds_changed(cx);
            }
            ws.panes
                .insert(1, inert_pane(&root, PaneKind::Terminal, cx));
            ws.panes
                .insert(3, inert_pane(&root, PaneKind::Terminal, cx));
            let saved = SavedPane {
                kind: PaneKind::Terminal,
                cwd: root.clone(),
                path: None,
                session: None,
                served: None,
                title: None,
            };
            ws.closed.push(Closed {
                space: 0,
                tab: 1,
                index: 0,
                pinned: false,
                layout: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(Slot::Open(1))),
                    second: Box::new(PaneTree::Leaf(Slot::Closed(saved))),
                },
                title: "Closed".into(),
            });
            ws.reopen_closed(window, cx);
            let reopened = ws
                .panes
                .keys()
                .copied()
                .find(|id| !matches!(id, 1 | 3))
                .unwrap();
            if small {
                // No room to halve the focus: the pane came back as a tab of
                // its own and the surviving tab is untouched.
                assert_eq!(ws.spaces[0].tabs.len(), 2);
                let original = ws.spaces[0].tabs.iter().find(|t| t.id == 1).unwrap();
                assert_eq!(original.state.leaves(), vec![1, 3]);
                assert_eq!(original.focused(), Some(1));
                let tab = ws.spaces[0].tabs.iter().find(|t| t.id != 1).unwrap();
                assert_eq!(tab.state.leaves(), vec![reopened]);
                // The new tab is the one shown, with the reopened pane focused.
                let shown = &ws.spaces[0].tabs[ws.spaces[0].active];
                assert_eq!(shown.id, tab.id);
                assert_eq!(shown.focused(), Some(reopened));
            } else {
                // Room to halve: it came back beside the focus, no new tab.
                assert_eq!(ws.spaces[0].tabs.len(), 1);
                let tab = &ws.spaces[0].tabs[0];
                assert!(tab.state.contains(&reopened));
                assert_eq!(tab.state.leaves().len(), 3);
            }
        });
    }

    #[gpui::test]
    fn reopen_beside_a_too_small_pane_opens_a_new_tab(cx: &mut TestAppContext) {
        exercise_reopen_beside(cx, true);
    }

    #[gpui::test]
    fn reopen_beside_a_pane_with_room_restores_beside(cx: &mut TestAppContext) {
        exercise_reopen_beside(cx, false);
    }

    /// The tab is as the close left it, but the window shrank since: the
    /// saved layout no longer fits, so the pane opens as a tab of its own
    /// instead of squeezing the surviving pane below the minimum size.
    #[gpui::test]
    fn reopen_after_the_window_shrank_opens_a_new_tab(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-shrunk-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        // Two panes side by side; 3 closed, leaving 1 alone in the tab.
        let mut source = Space::new("Source".into(), root.clone());
        source.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Leaf(1),
                focused: 1,
            },
        });

        with_workspace(cx, vec![source], 0, move |ws, window, cx| {
            ws.panes
                .insert(1, inert_pane(&root, PaneKind::Terminal, cx));
            ws.closed.push(Closed {
                space: 0,
                tab: 1,
                index: 0,
                pinned: false,
                layout: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(open(1))),
                    second: Box::new(PaneTree::Leaf(closed(PaneKind::Terminal, &root))),
                },
                title: "Closed".into(),
            });
            // The window shrinks between the close and the reopen.
            window.resize(size(px(400.), px(600.)));
            window.bounds_changed(cx);

            ws.reopen_closed(window, cx);
            let reopened = ws.panes.keys().copied().find(|id| *id != 1).unwrap();
            assert_eq!(ws.spaces[0].tabs.len(), 2, "opened as its own tab");
            let original = ws.spaces[0].tabs.iter().find(|t| t.id == 1).unwrap();
            assert_eq!(original.state.leaves(), vec![1], "surviving tab untouched");
            let shown = &ws.spaces[0].tabs[ws.spaces[0].active];
            assert_ne!(shown.id, 1);
            assert_eq!(shown.state.leaves(), vec![reopened]);
            assert_eq!(shown.focused(), Some(reopened));
        });
    }

    fn saved(kind: PaneKind, cwd: &std::path::Path) -> SavedPane {
        SavedPane {
            kind,
            cwd: cwd.to_path_buf(),
            path: None,
            served: None,
            session: None,
            title: None,
        }
    }

    fn open(id: PaneId) -> Slot {
        Slot::Open(id)
    }

    fn closed(kind: PaneKind, cwd: &std::path::Path) -> Slot {
        Slot::Closed(saved(kind, cwd))
    }

    /// The single closed pane's placement in the saved layout.
    #[test]
    fn placement_records_neighbour_axis_and_side() {
        let layout = PaneTree::Split {
            axis: SplitAxis::Horizontal,
            ratio: 0.5,
            first: Box::new(PaneTree::Leaf(open(1))),
            second: Box::new(PaneTree::Split {
                axis: SplitAxis::Vertical,
                ratio: 0.5,
                first: Box::new(PaneTree::Leaf(open(2))),
                second: Box::new(PaneTree::Leaf(closed(
                    PaneKind::Terminal,
                    std::path::Path::new("/x"),
                ))),
            }),
        };
        let placement = closed_placement(&layout).expect("one closed leaf");
        assert_eq!(placement.neighbour, 2);
        assert_eq!(placement.axis, SplitAxis::Vertical);
        assert!(!placement.before, "3 sat below 2, so after");

        // [[A / B] | C]: closing B (after A) has neighbour A.
        let layout = PaneTree::Split {
            axis: SplitAxis::Horizontal,
            ratio: 0.5,
            first: Box::new(PaneTree::Split {
                axis: SplitAxis::Vertical,
                ratio: 0.5,
                first: Box::new(PaneTree::Leaf(open(1))),
                second: Box::new(PaneTree::Leaf(closed(
                    PaneKind::Terminal,
                    std::path::Path::new("/x"),
                ))),
            }),
            second: Box::new(PaneTree::Leaf(open(3))),
        };
        let placement = closed_placement(&layout).expect("one closed leaf");
        assert_eq!(placement.neighbour, 1);
        assert_eq!(placement.axis, SplitAxis::Vertical);
        assert!(!placement.before, "B sat below A, so after");

        // Two closed leaves: no single placement.
        let two = PaneTree::Split {
            axis: SplitAxis::Horizontal,
            ratio: 0.5,
            first: Box::new(PaneTree::Leaf(closed(
                PaneKind::Terminal,
                std::path::Path::new("/x"),
            ))),
            second: Box::new(PaneTree::Leaf(closed(
                PaneKind::Terminal,
                std::path::Path::new("/x"),
            ))),
        };
        assert!(closed_placement(&two).is_none());
    }

    /// Same split structure but different leaf values.
    /// The closed pane's tab is not the one on screen (another tab of the
    /// same workspace, or a tab of another workspace): its own panes decide
    /// whether there is room, and a new tab lands in its own workspace.
    fn exercise_reopen_off_screen(cx: &mut TestAppContext, other_workspace: bool) {
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-off-screen-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        // Tab 1 changed since the close (two panes where it recorded one
        // beside the closed pane); tab 2, a single pane, is the one shown.
        let mut source = Space::new("Source".into(), root.clone());
        source.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(1)),
                    second: Box::new(PaneTree::Leaf(3)),
                },
                focused: 1,
            },
        });
        let shown_tab = Tab {
            id: 2,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Leaf(4),
                focused: 4,
            },
        };
        let (spaces, current) = if other_workspace {
            let mut other = Space::new("Other".into(), root.clone());
            other.tabs.push(shown_tab);
            (vec![source, other], 1)
        } else {
            source.tabs.push(shown_tab);
            source.active = 1;
            (vec![source], 0)
        };

        with_workspace(cx, spaces, current, move |ws, window, cx| {
            // Room for the single pane shown, none to halve tab 1's panes.
            window.resize(size(px(400.), px(600.)));
            window.bounds_changed(cx);
            for id in [1, 3, 4] {
                ws.panes
                    .insert(id, inert_pane(&root, PaneKind::Terminal, cx));
            }
            ws.closed.push(Closed {
                space: 0,
                tab: 1,
                index: 0,
                pinned: false,
                layout: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(open(1))),
                    second: Box::new(PaneTree::Leaf(closed(PaneKind::Terminal, &root))),
                },
                title: "Closed".into(),
            });
            ws.reopen_closed(window, cx);
            let reopened = ws
                .panes
                .keys()
                .copied()
                .find(|id| !matches!(id, 1 | 3 | 4))
                .unwrap();
            // Tab 1 kept its two panes: the reopened one got its own tab, in
            // the closed tab's workspace, and that tab is shown and focused.
            let original = ws.spaces[0].tabs.iter().find(|t| t.id == 1).unwrap();
            assert_eq!(original.state.leaves(), vec![1, 3]);
            assert_eq!(ws.current, 0);
            let shown = &ws.spaces[0].tabs[ws.spaces[0].active];
            assert_eq!(shown.state.leaves(), vec![reopened]);
            assert_eq!(shown.focused(), Some(reopened));
            if other_workspace {
                assert_eq!(ws.spaces[0].tabs.len(), 2);
                assert_eq!(ws.spaces[1].tabs.len(), 1);
            } else {
                assert_eq!(ws.spaces[0].tabs.len(), 3);
            }
        });
    }

    #[gpui::test]
    fn reopen_into_a_hidden_tab_measures_that_tab(cx: &mut TestAppContext) {
        exercise_reopen_off_screen(cx, false);
    }

    #[gpui::test]
    fn reopen_as_a_tab_lands_in_the_closed_tabs_workspace(cx: &mut TestAppContext) {
        exercise_reopen_off_screen(cx, true);
    }

    /// The surviving panes were rearranged after the close (same number of
    /// panes, different axis): reopening must keep that arrangement.
    #[gpui::test]
    fn reopen_keeps_a_layout_rearranged_since_the_close(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-rearranged-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        // Closed from [[1 | 2] / B]; since then 2 was dragged below 1.
        let mut source = Space::new("Source".into(), root.clone());
        source.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Split {
                    axis: SplitAxis::Vertical,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(1)),
                    second: Box::new(PaneTree::Leaf(2)),
                },
                focused: 1,
            },
        });

        with_workspace(cx, vec![source], 0, move |ws, window, cx| {
            window.resize(size(px(1600.), px(1200.)));
            window.bounds_changed(cx);
            for id in [1, 2] {
                ws.panes
                    .insert(id, inert_pane(&root, PaneKind::Terminal, cx));
            }
            ws.closed.push(Closed {
                space: 0,
                tab: 1,
                index: 0,
                pinned: false,
                layout: PaneTree::Split {
                    axis: SplitAxis::Vertical,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Split {
                        axis: SplitAxis::Horizontal,
                        ratio: 0.5,
                        first: Box::new(PaneTree::Leaf(open(1))),
                        second: Box::new(PaneTree::Leaf(open(2))),
                    }),
                    second: Box::new(PaneTree::Leaf(closed(PaneKind::Terminal, &root))),
                },
                title: "Closed".into(),
            });
            ws.reopen_closed(window, cx);
            let reopened = ws
                .panes
                .keys()
                .copied()
                .find(|id| !matches!(id, 1 | 2))
                .unwrap();
            let tree = ws.spaces[0].tabs[0].built_tree().expect("built");
            assert_eq!(tree.leaves(), vec![1, 2, reopened]);
            // 1 and 2 stay stacked: no side-by-side split came back.
            fn has_horizontal(tree: &PaneTree<PaneId>) -> bool {
                match tree {
                    PaneTree::Leaf(_) => false,
                    PaneTree::Split {
                        axis,
                        first,
                        second,
                        ..
                    } => {
                        *axis == SplitAxis::Horizontal
                            || has_horizontal(first)
                            || has_horizontal(second)
                    }
                }
            }
            assert!(
                !has_horizontal(tree),
                "the rearranged stack was undone: {tree:?}"
            );
        });
    }

    /// Reopening a pane restores its original split axis and side when the
    /// tab changed since the close.
    fn exercise_reopen_axis(cx: &mut TestAppContext, cramped: bool) {
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-axis-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        // The tab changed since the close: the neighbour (2) now sits beside
        // a brand-new pane (3), where the close recorded 2 with the closed
        // pane stacked below it.
        let mut source = Space::new("Source".into(), root.clone());
        source.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(2)),
                    second: Box::new(PaneTree::Leaf(3)),
                },
                focused: 2,
            },
        });

        with_workspace(cx, vec![source], 0, move |ws, window, cx| {
            if cramped {
                // No room to split 2 horizontally, but enough height to stack.
                window.resize(size(px(560.), px(900.)));
                window.bounds_changed(cx);
            } else {
                window.resize(size(px(1600.), px(900.)));
                window.bounds_changed(cx);
            }
            ws.panes
                .insert(2, inert_pane(&root, PaneKind::Terminal, cx));
            ws.panes
                .insert(3, inert_pane(&root, PaneKind::Terminal, cx));
            ws.closed.push(Closed {
                space: 0,
                tab: 1,
                index: 0,
                pinned: false,
                // At close time the pane was stacked below its neighbour (2).
                layout: PaneTree::Split {
                    axis: SplitAxis::Vertical,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Leaf(open(2))),
                    second: Box::new(PaneTree::Leaf(closed(PaneKind::Terminal, &root))),
                },
                title: "Closed".into(),
            });
            ws.reopen_closed(window, cx);
            let reopened = ws
                .panes
                .keys()
                .copied()
                .find(|id| !matches!(id, 2 | 3))
                .expect("the pane came back");
            // No new tab in either case: it came back into the surviving tab.
            assert_eq!(ws.spaces[0].tabs.len(), 1);
            let tree = ws.spaces[0].tabs[0].built_tree().expect("built");
            assert_eq!(tree.leaves(), vec![2, reopened, 3]);
            // The pane is stacked below its neighbour, not beside it.
            let (axis, before) = split_axis_of(tree, reopened).expect("split holds the pane");
            assert_eq!(axis, SplitAxis::Vertical);
            assert!(!before, "the pane sat below its neighbour");
        });
    }

    /// The immediate split holding `pane`, with its axis and whether `pane`
    /// is its first child.
    fn split_axis_of(tree: &PaneTree<PaneId>, pane: PaneId) -> Option<(SplitAxis, bool)> {
        match tree {
            PaneTree::Leaf(_) => None,
            PaneTree::Split {
                axis,
                first,
                second,
                ..
            } => {
                if matches!(**first, PaneTree::Leaf(id) if id == pane) {
                    Some((*axis, true))
                } else if matches!(**second, PaneTree::Leaf(id) if id == pane) {
                    Some((*axis, false))
                } else {
                    split_axis_of(first, pane).or_else(|| split_axis_of(second, pane))
                }
            }
        }
    }

    #[gpui::test]
    fn reopen_restores_the_original_split_axis(cx: &mut TestAppContext) {
        exercise_reopen_axis(cx, false);
    }

    #[gpui::test]
    fn reopen_stacks_instead_of_a_tab_when_only_height_fits(cx: &mut TestAppContext) {
        exercise_reopen_axis(cx, true);
    }

    /// Neighbour gone: fall back to beside the surviving focus, as before.
    #[gpui::test]
    fn reopen_with_a_missing_neighbour_falls_back_beside_the_focus(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "gentle-reopen-missing-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        // [[1 / 2] | 3]: 2 was split below its neighbour 1; 3 has focus.
        let mut source = Space::new("Source".into(), root.clone());
        source.tabs.push(Tab {
            id: 1,
            pinned: false,
            state: TabState::Built {
                zoomed: false,
                tree: PaneTree::Split {
                    axis: SplitAxis::Horizontal,
                    ratio: 0.5,
                    first: Box::new(PaneTree::Split {
                        axis: SplitAxis::Vertical,
                        ratio: 0.5,
                        first: Box::new(PaneTree::Leaf(1)),
                        second: Box::new(PaneTree::Leaf(2)),
                    }),
                    second: Box::new(PaneTree::Leaf(3)),
                },
                focused: 3,
            },
        });

        with_workspace(cx, vec![source], 0, move |ws, window, cx| {
            // Room to halve the focus horizontally.
            window.resize(size(px(1600.), px(900.)));
            window.bounds_changed(cx);
            for id in [1, 2, 3] {
                ws.panes
                    .insert(id, inert_pane(&root, PaneKind::Terminal, cx));
            }

            // 2 closes through the real close path, recorded against its
            // neighbour 1 below it.
            ws.close_pane_now(2, window, cx);
            assert_eq!(ws.closed.len(), 1, "the close was recorded");
            let placement = closed_placement(&ws.closed[0].layout).expect("one closed pane");
            assert_eq!(placement.neighbour, 1);
            assert_eq!(placement.axis, SplitAxis::Vertical);

            // 1 then leaves the tab for one of its own, without a close
            // record: no neighbour left to split from, only the focus (3).
            ws.move_pane_to_new_tab(1, None, window, cx);
            let original = ws.spaces[0].tabs.iter().find(|t| t.id == 1).unwrap();
            assert_eq!(original.state.leaves(), vec![3]);
            assert!(!original.state.contains(&placement.neighbour));
            assert_eq!(ws.spaces[0].tabs.len(), 2);

            ws.reopen_closed(window, cx);
            let reopened = ws
                .panes
                .keys()
                .copied()
                .find(|id| !matches!(id, 1..=3))
                .expect("the pane came back");
            // No new tab: it came back into the tab it was closed from.
            assert_eq!(ws.spaces[0].tabs.len(), 2);
            let original = ws.spaces[0].tabs.iter().find(|t| t.id == 1).unwrap();
            assert_eq!(original.state.leaves(), vec![3, reopened]);
            // Beside the surviving focus, not stacked below the gone one.
            let tree = original.built_tree().expect("built");
            let (axis, before) = split_axis_of(tree, reopened).expect("split holds the pane");
            assert_eq!(axis, SplitAxis::Horizontal);
            assert!(!before, "after the focus, on its right");
            // The tab it came back into is shown, with the pane focused.
            assert_eq!(ws.spaces[0].active, 0);
            assert_eq!(original.focused(), Some(reopened));
        });
    }
}
