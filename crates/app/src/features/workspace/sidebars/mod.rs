//! The left sidebar for vertical tabs: every workspace a group that opens
//! in place with its tabs (`accordion`), built from the shared pieces in
//! `parts`. It acts through the same operations as the horizontal strip.

use super::badge::Mark;
use super::tab_panel::TabMenu;
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::language;

mod accordion;
mod bots;
mod compact;
mod keys;
mod machines;
mod parts;

pub use keys::bind_keys;
pub(super) use keys::{TabList, TabListKind};

/// One tab as the sidebar draws it.
#[derive(Clone)]
pub(super) struct TabEntry {
    /// Its workspace's index.
    pub space: usize,
    /// Its index among its workspace's tabs.
    pub index: usize,
    /// The tab's id.
    pub id: usize,
    /// The focused pane of a built tab; `None` while it is unbuilt.
    pub pane: Option<PaneId>,
    pub title: SharedString,
    pub kind: PaneKind,
    /// Active, in the shown workspace: the tab on screen.
    pub shown: bool,
    pub pinned: bool,
    pub running: bool,
    pub needs_you: bool,
    /// This machine's server lists one of its agents as stopped, failing.
    pub failed: bool,
    /// One of the tab's server sessions is listed asleep.
    pub asleep: bool,
    /// Panes tiled in the tab.
    pub panes: usize,
    /// Its agent's task list (drawn while Progress on tab is on).
    pub todo: Option<crate::features::session::TodoBrief>,
}

impl TabEntry {
    /// The kind icon carries the tab's state, like the horizontal strip:
    /// amber when an agent needs you, the accent while one works, faint
    /// while it sleeps (calm, never a warning).
    pub fn tone(&self) -> Hsla {
        if self.needs_you {
            ui::warning()
        } else if self.running {
            ui::accent()
        } else if self.asleep {
            ui::faint()
        } else if self.shown {
            ui::fg()
        } else {
            ui::muted()
        }
    }

    /// The expanded navigator's inline loading, attention or failure
    /// indicator.
    pub fn status_dot(&self, reduce_motion: bool) -> Option<Div> {
        expanded_agent_status(self.running, self.needs_you, reduce_motion)
            .or_else(|| self.failed.then(failed_agent_status))
            .or_else(|| self.asleep.then(asleep_agent_status))
    }

    pub fn tooltip(&self, cx: &App) -> SharedString {
        if self.panes > 1 {
            format!(
                "{} · {} {}",
                self.title,
                self.panes,
                language::text(cx, "workspace.tabs.panes")
            )
            .into()
        } else {
            self.title.clone()
        }
    }
}

/// Keep the loading indicator in the same slot as the attention dot.
/// No perimeter animation in expanded rows.
fn expanded_agent_status(running: bool, needs_you: bool, reduce_motion: bool) -> Option<Div> {
    if !running && !needs_you {
        return None;
    }
    let slot = h_flex()
        .flex_none()
        .size(rems(12. / 16.))
        .items_center()
        .justify_center();
    Some(if needs_you {
        slot.child(div().size(rems(6. / 16.)).rounded_full().bg(ui::warning()))
    } else if reduce_motion {
        slot.child(
            Icon::new(IconName::Loader)
                .xsmall()
                .text_color(ui::accent()),
        )
    } else {
        slot.child(ui::spinner(gpui_kit::component::Size::XSmall, ui::accent()))
    })
}

/// A faint moon in the same slot: the session sleeps, with no agent of its
/// own until the person uses it.
pub(super) fn asleep_agent_status() -> Div {
    h_flex()
        .flex_none()
        .size(rems(12. / 16.))
        .items_center()
        .justify_center()
        .child(Icon::new(IconName::Moon).xsmall().text_color(ui::faint()))
}

/// A red dot in the same slot: the agent stopped, failing.
fn failed_agent_status() -> Div {
    h_flex()
        .flex_none()
        .size(rems(12. / 16.))
        .items_center()
        .justify_center()
        .child(div().size(rems(6. / 16.)).rounded_full().bg(ui::danger()))
}

/// One workspace as the sidebar draws it.
pub(super) struct SpaceEntry {
    pub index: usize,
    pub name: SharedString,
    pub mark: Mark,
    pub current: bool,
    pub activity: Activity,
    pub tabs: usize,
}

impl SpaceEntry {
    /// The workspace switcher's dot: amber when an agent needs you, the
    /// accent while one works.
    pub fn dot(&self, cx: &App) -> Option<(Hsla, String)> {
        if self.activity.needs_you > 0 {
            Some((
                ui::warning(),
                language::text(cx, "workspace.sidebar.entry.needs_you"),
            ))
        } else if self.activity.working > 0 {
            Some((
                ui::accent(),
                language::text(cx, "workspace.sidebar.entry.working"),
            ))
        } else {
            None
        }
    }

    /// Name, tab count and activity, for a tooltip.
    pub fn tooltip(&self, cx: &App) -> SharedString {
        let tabs = format!(
            "{} {}",
            self.tabs,
            language::text(
                cx,
                if self.tabs == 1 {
                    "workspace.tabs.one"
                } else {
                    "workspace.tabs.other"
                }
            )
        );
        match self.dot(cx) {
            Some((_, what)) => format!("{} · {tabs} · {what}", self.name),
            None => format!("{} · {tabs}", self.name),
        }
        .into()
    }
}

/// The navigator's name for a pane kind.
pub(super) fn pane_kind_name(kind: PaneKind, cx: &App) -> String {
    let key = match kind {
        PaneKind::Agent => "workspace.pane_kind.agent",
        PaneKind::Terminal => "workspace.pane_kind.terminal",
        PaneKind::File => "workspace.pane_kind.file",
        PaneKind::History => "workspace.pane_kind.git",
        PaneKind::Canvas => "workspace.pane_kind.canvas",
        PaneKind::Tower => "workspace.pane_kind.tower",
        PaneKind::Browser => "workspace.pane_kind.browser",
    };
    language::text(cx, key)
}

/// What a tab not built yet shows: the name it had, its file, or its kind
/// and folder.
pub(super) fn saved_title(pane: &SavedPane, cx: &App) -> SharedString {
    let name = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    };
    if let Some(title) = &pane.title {
        return title.clone().into();
    }
    if let Some(path) = &pane.path {
        return name(path).into();
    }
    format!("{} · {}", pane_kind_name(pane.kind, cx), name(&pane.cwd)).into()
}

impl Workspace {
    /// The left sidebar's content.
    pub(super) fn render_tab_sidebar(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        // Compact here is the effective one (also when the window is too
        // narrow), which the scroll anchor needs to pick the right list.
        self.tab_list.rail_shown.set(compact);
        if compact {
            self.render_compact_sidebar(self.sidebar_compact, cx)
        } else {
            self.render_accordion_sidebar(cx)
        }
    }

    /// The workspaces as the sidebar lists them. While a machine is
    /// selected none shows as current: there is one selection, and the
    /// shortcuts act on it.
    pub(super) fn sidebar_spaces(&self, cx: &App) -> Vec<SpaceEntry> {
        self.spaces
            .iter()
            .enumerate()
            .map(|(index, space)| SpaceEntry {
                index,
                name: space.name.clone().into(),
                mark: Mark::of(space),
                current: index == self.current && self.selected_machine.is_none(),
                activity: self.space_activity(space),
                tabs: space
                    .tabs
                    .iter()
                    .filter(|tab| self.tab_machine(&tab.state, cx).is_none())
                    .count(),
            })
            .collect()
    }

    /// The machine (its key) whose session a tab follows: such a tab lists
    /// under that machine, not under its workspace.
    pub(in super::super) fn tab_machine(&self, state: &TabState, cx: &App) -> Option<String> {
        let TabState::Built { focused, .. } = state else {
            return None;
        };
        let session = self.panes.get(focused)?.session.as_ref()?.read(cx);
        session.remote_session().map(|at| at.machine.clone())
    }

    /// The tabs of workspace `index`: built ones with their panes' titles and
    /// state, unbuilt ones from what was saved (idle, no live pane). Tabs
    /// following another machine's session list under that machine.
    /// They come in the order they are drawn ([`tab_order`]).
    pub(super) fn sidebar_tabs(&self, index: usize, cx: &App) -> Vec<TabEntry> {
        let Some(space) = self.spaces.get(index) else {
            return Vec::new();
        };
        let current = index == self.current && self.selected_machine.is_none();
        let failed = self.failed_here(cx);
        let mut entries: Vec<Option<TabEntry>> = space
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let shown = current && i == space.active;
                match &tab.state {
                    TabState::Unbuilt(saved) => {
                        let focused = tab.state.saved_focused();
                        TabEntry {
                            space: index,
                            index: i,
                            id: tab.id,
                            pane: None,
                            title: focused
                                .map(|pane| saved_title(pane, cx))
                                .unwrap_or_default(),
                            kind: focused.map_or(PaneKind::Agent, |p| p.kind),
                            shown,
                            pinned: tab.pinned,
                            running: false,
                            needs_you: false,
                            failed: false,
                            asleep: self.tab_asleep(tab, cx),
                            panes: saved.layout.len(),
                            todo: None,
                        }
                    }
                    TabState::Built { tree, focused, .. } => {
                        let leaves = tree.leaves();
                        TabEntry {
                            space: index,
                            index: i,
                            id: tab.id,
                            pane: Some(*focused),
                            title: self.pane_title(*focused),
                            kind: self
                                .panes
                                .get(focused)
                                .map_or(PaneKind::Agent, |p| p.item.kind),
                            shown,
                            pinned: tab.pinned,
                            running: self.tab_running(tab),
                            needs_you: leaves
                                .iter()
                                .any(|pane| self.panes.get(pane).is_some_and(|p| p.needs_you)),
                            failed: leaves.iter().any(|pane| {
                                self.panes
                                    .get(pane)
                                    .and_then(|p| p.session.as_ref())
                                    .and_then(|session| session.read(cx).served())
                                    .is_some_and(|served| failed.iter().any(|id| id == served))
                            }),
                            asleep: self.tab_asleep(tab, cx),
                            panes: leaves.len(),
                            todo: self.tab_todo(tab),
                        }
                    }
                }
            })
            .map(Some)
            .collect();
        // Another machine's tabs list under it, not here; `entries` stays
        // indexed by tab, as the display order reads it.
        for (entry, tab) in entries.iter_mut().zip(&space.tabs) {
            if self.tab_machine(&tab.state, cx).is_some() {
                *entry = None;
            }
        }
        self.tab_display_order(index, cx)
            .into_iter()
            .filter_map(|i| entries.get_mut(i)?.take())
            .collect()
    }

    /// The expanded Workspaces rows. Palette and rail navigation keep every
    /// terminal tab because neither lists the open terminals under Machines.
    fn accordion_tabs(&self, index: usize, cx: &App) -> Vec<TabEntry> {
        let mut tabs = self.visible_tabs(index, cx);
        tabs.retain(|tab| {
            !self.tab_lists_under_machine(&self.spaces[index].tabs[tab.index].state, cx)
        });
        tabs
    }

    /// A click on a tab of any workspace: switch there first, then show it;
    /// a double-click on one of the shown workspace renames it. Modifier
    /// clicks in the shown workspace update the multi-selection instead.
    pub(super) fn open_sidebar_tab(
        &mut self,
        space: usize,
        index: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if space != self.current {
            // Make the clicked tab the target's active one first, so only it
            // is built when the workspace opens.
            if let Some(target) = self.spaces.get_mut(space)
                && index < target.tabs.len()
            {
                target.active = index;
            }
            self.switch_workspace(space, window, cx);
        } else {
            // Ranges follow the tabs the search leaves visible.
            let tabs = if self.tab_list.rail_shown.get() {
                self.visible_tabs(space, cx)
            } else {
                self.accordion_tabs(space, cx)
            };
            let visible: Vec<usize> = tabs.into_iter().map(|t| t.id).collect();
            self.on_tab_click(index, event, Some(visible), window, cx);
        }
    }

    /// Whether the Accordion shows workspace `index`'s tabs.
    pub(super) fn sidebar_space_open(&self, index: usize) -> bool {
        self.spaces
            .get(index)
            .is_some_and(|space| space.sidebar_expanded)
    }

    pub(super) fn toggle_sidebar_space(&mut self, index: usize, cx: &mut Context<Self>) {
        let open = !self.sidebar_space_open(index);
        if let Some(space) = self.spaces.get_mut(index) {
            space.sidebar_expanded = open;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// What a tab row does: a click opens the tab, and a tab of
    /// the shown workspace drags to reorder and has the tab menu on a
    /// right-click. Add it after the row's children.
    pub(super) fn tab_row_behavior(
        &self,
        row: Stateful<Div>,
        tab: &TabEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (space, index, id) = (tab.space, tab.index, tab.id);
        let row = row
            .debug_selector(|| format!("sidebar-tab-{space}-{index}"))
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.open_sidebar_tab(space, index, event, window, cx)
            }));
        let tabs = &self.spaces[space].tabs;
        let actions = TabMenu {
            space,
            id,
            can_rename: tab.kind == PaneKind::Agent && tab.pane.is_some() && space == self.current,
            pinned: tab.pinned,
            can_up: index > 0 && tabs[index - 1].pinned == tab.pinned,
            can_down: index + 1 < tabs.len() && tabs[index + 1].pinned == tab.pinned,
            compact: false,
            on_server: self.tab_runs_on_server(&tabs[index], cx),
        };
        // The menu works on any tab, built or not, in any workspace: it only
        // reorders, pins or closes. Dragging reorders within the shown one.
        let row = row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_tab_menu(actions, event.position, window, cx);
            }),
        );
        let row = row.on_drag(
            TabDrag {
                tab: id,
                title: tab.title.clone(),
            },
            |drag, _, _, cx| cx.new(|_| DragChip(drag.title.clone())),
        );
        if space == self.current {
            row.drag_over::<TabDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
                .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                    this.move_tab(drag.tab, index, cx);
                }))
                .drag_over::<PaneDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
                .on_drop(cx.listener(move |this, drag: &PaneDrag, window, cx| {
                    this.drop_pane_on_tab_list(drag.pane, index, window, cx);
                }))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    /// A tab's title, or the rename field while it is being renamed.
    pub(super) fn tab_title(
        &self,
        tab: &TabEntry,
        size: f32,
        color: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(rename) = self
            .renaming
            .as_ref()
            .filter(|r| tab.space == self.current && Some(r.pane) == tab.pane)
        {
            return div()
                .flex_1()
                .min_w_0()
                .h(rems(20. / 16.))
                .px_1()
                .rounded_md()
                .bg(ui::well())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(Self::cancel_tab_rename))
                .child(Input::new(&rename.input).appearance(false).xsmall())
                .into_any_element();
        }
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .text_size(rems(size / 16.))
            .text_color(color)
            .child(tab.title.clone())
            .into_any_element()
    }

    /// A tab's kind icon in its state's tone.
    pub(super) fn tab_icon(tab: &TabEntry) -> Icon {
        Icon::new(tab.kind.icon()).small().text_color(tab.tone())
    }

    /// A New workspace button: the workspace switcher, like Search
    /// workspaces, its tooltip with the switcher's shortcut.
    pub(super) fn new_workspace_button(
        id: &'static str,
        icon: IconName,
        cx: &mut Context<Self>,
    ) -> ActionButton {
        ActionButton::new(id)
            .ghost()
            .xsmall()
            .icon(Icon::new(icon))
            .tooltip(ui::with_action_keys(
                &language::text(cx, "workspace.menu.new_workspace"),
                &OpenWorkspaces,
                None,
                cx,
            ))
            .on_click(cx.listener(|this, _, window, cx| this.open_workspace_switcher(window, cx)))
    }

    /// Open the workspace switcher, where workspaces are made and removed.
    pub(super) fn open_workspace_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(Category::Workspaces, window, cx);
    }

    /// New agent and new terminal, at the foot of the sidebar.
    pub(super) fn new_tab_tiles(
        &self,
        (agent, terminal): (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> Div {
        h_flex()
            .flex_none()
            .p_2()
            .gap_1p5()
            .child(Self::new_tab_tile(
                agent,
                IconName::Bot,
                language::text(cx, "workspace.pane_kind.agent").into(),
                ui::with_action_keys(
                    &language::text(cx, "workspace.menu.new_agent_tab"),
                    &NewTab,
                    None,
                    cx,
                ),
                cx.listener(|this, _, window, cx| this.on_new_tab(&NewTab, window, cx)),
            ))
            .child(Self::new_tab_tile(
                terminal,
                IconName::SquareTerminal,
                language::text(cx, "workspace.pane_kind.terminal").into(),
                ui::with_action_keys(
                    &language::text(cx, "workspace.menu.new_terminal_tab"),
                    &NewTerminalTab,
                    None,
                    cx,
                ),
                cx.listener(|this, _, window, cx| {
                    this.on_new_terminal_tab(&NewTerminalTab, window, cx)
                }),
            ))
    }
}
