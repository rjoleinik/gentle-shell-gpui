//! Tab placement and the tab operations the vertical sidebar shares with the
//! horizontal strip. It shares the window's existing tabs, panes and
//! persisted workspaces; no second tab model is created. The sidebar itself
//! is drawn in `sidebars/`.

use super::*;
use crate::shared::language;

fn platform_select_modifier(event: &ClickEvent, cx: &App) -> bool {
    event.modifiers().secondary(cx)
}

impl Workspace {
    /// The main navigator stays on the left; this button only switches
    /// between the expanded panel and the narrow icon rail. Tabs stay visible.
    pub(super) fn toggle_sidebar_compact(&mut self, cx: &mut Context<Self>) {
        self.set_sidebar_compact(!self.sidebar_compact, cx);
    }

    pub(super) fn set_sidebar_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.tab_layout != TabLayout::Vertical || self.sidebar_compact == compact {
            return;
        }
        self.cancel_workspace_rename_state(cx);
        self.sidebar_compact = compact;
        self.tabs_sidebar_motion.revision += 1;
        self.layout_profiles.current_mut().workspace_visible = !compact;
        self.schedule_save(cx);
        cx.notify();
    }

    /// Whether the left navigator's vertical panel is showing (expanded or
    /// rail), only in vertical placement.
    pub(super) fn tabs_sidebar_visible(&self) -> bool {
        self.navigation_visible()
    }

    /// Live state for the Configuration screen, which observes the workspace
    /// rather than keeping a stale copy.
    pub fn tab_layout(&self) -> TabLayout {
        self.tab_layout
    }

    pub fn sidebar_compact(&self) -> bool {
        self.sidebar_compact
    }

    pub fn tabs_sidebar_hidden(&self) -> bool {
        self.tabs_sidebar_hidden
    }

    /// Resize only the expanded navigator, keeping its width while compact.
    pub(super) fn resize_tab_sidebar(&mut self, width: f32, cx: &mut Context<Self>) {
        if !self.navigation_visible() || self.sidebar_compact || !width.is_finite() {
            return;
        }
        let width = gentle_core::workspaces::saved_sidebar_width(width);
        if self.tabs_sidebar_width != width {
            self.tabs_sidebar_width = width;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// All presentation controls share one idempotent, persisted state change.
    pub(super) fn set_tab_layout(&mut self, layout: TabLayout, cx: &mut Context<Self>) {
        if self.tab_layout == layout {
            return;
        }
        self.cancel_workspace_rename_state(cx);
        let was_open = self.navigation_visible();
        // The existing command to switch to vertical tabs opens the full
        // navigator. Configuration can explicitly request compact tabs.
        if layout == TabLayout::Vertical && self.tab_layout == TabLayout::Horizontal {
            self.sidebar_compact = false;
        }
        let profile = self.layout_profiles.current_mut();
        profile.tabs_visible = true;
        profile.tabs_sidebar_hidden = false;
        profile.tab_layout = layout;
        profile.workspace_visible = layout == TabLayout::Vertical && !self.sidebar_compact;
        self.sidebar_compact = profile.navigation_compact();
        self.tab_layout = layout;
        self.tabs_sidebar_hidden = false;
        // Change placement atomically, without a frame with zero or two tab lists.
        self.tabs_sidebar_motion.retarget(was_open, true);
        // File browsing is a separate right sidebar; switching tab placement
        // must neither open nor hide that independent panel.
        self.schedule_save(cx);
        cx.notify();
    }

    /// The horizontal strip and the sidebar use the same placement menu.
    /// With vertical tabs it also switches the navigator to the icon rail.
    pub(super) fn tab_placement_menu(
        menu: PopupMenu,
        layout: TabLayout,
        compact: bool,
        workspace: WeakEntity<Self>,
        cx: &App,
    ) -> PopupMenu {
        let horizontal = workspace.clone();
        let vertical = workspace.clone();
        menu.item(
            PopupMenuItem::new(language::text(cx, "workspace.tabs.horizontal"))
                .checked(layout == TabLayout::Horizontal)
                .on_click(move |_, _, cx| {
                    let _ = horizontal.update(cx, |this, cx| {
                        this.set_tab_layout(TabLayout::Horizontal, cx)
                    });
                }),
        )
        .item(
            PopupMenuItem::new(language::text(cx, "workspace.tabs.vertical"))
                .checked(layout == TabLayout::Vertical)
                .on_click(move |_, _, cx| {
                    let _ = vertical
                        .update(cx, |this, cx| this.set_tab_layout(TabLayout::Vertical, cx));
                }),
        )
        .when(layout == TabLayout::Vertical, |menu| {
            menu.separator().item(
                keyed_menu_item(
                    language::text(cx, "workspace.tabs.compact_sidebar"),
                    &ToggleCompactSidebar,
                )
                .checked(compact)
                .on_click(move |_, _, cx| {
                    let _ = workspace.update(cx, |this, cx| this.toggle_sidebar_compact(cx));
                }),
            )
        })
    }

    /// Move the existing tab, including all its live pane entities, without
    /// closing it or changing the agents' working directories.
    pub(super) fn move_tab_to_workspace(
        &mut self,
        id: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self
            .spaces
            .iter()
            .position(|s| s.tabs.iter().any(|t| t.id == id))
        else {
            return;
        };
        if from == to || to >= self.spaces.len() {
            return;
        }
        self.finish_tab_rename(true, window, cx);
        let Some(index) = transfer_tab(&mut self.spaces, from, to, id) else {
            return;
        };
        self.clear_tab_selection(cx);
        self.spaces[to].sidebar_expanded = true;
        self.spaces[to].active = index;
        self.switch_workspace(to, window, cx);
    }

    /// Keep the selected tab stable when rows move, and pins ahead of other
    /// tabs. Works on any workspace's tabs, built or not.
    fn with_reordered_tabs(
        &mut self,
        space: usize,
        change: impl FnOnce(&mut Vec<Tab>),
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.spaces.get_mut(space) else {
            return;
        };
        reorder_keeping_active(space, change);
        self.schedule_save(cx);
        cx.notify();
    }

    fn toggle_tab_pin(&mut self, space: usize, id: usize, cx: &mut Context<Self>) {
        self.with_reordered_tabs(space, |tabs| toggle_pin(tabs, id), cx);
    }

    fn move_tab_by(&mut self, space: usize, id: usize, direction: isize, cx: &mut Context<Self>) {
        self.with_reordered_tabs(space, |tabs| move_by(tabs, id, direction), cx);
    }

    /// One of the sidebar footer's two new-tab tiles: a `surface` button the
    /// height of a field with its icon and label, lifting to `fg` on hover;
    /// the tooltip names the tab and its shortcut.
    pub(super) fn new_tab_tile(
        id: &'static str,
        icon: IconName,
        label: SharedString,
        tooltip: SharedString,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        h_flex()
            .id(id)
            .flex_1()
            .min_w_0()
            .h(rems(34. / 16.))
            .px_2()
            .gap_2()
            .justify_center()
            .rounded_lg()
            .bg(ui::surface())
            .cursor_pointer()
            .text_size(rems(12.5 / 16.))
            .text_color(ui::muted())
            .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(on_click)
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(Icon::new(icon).small())
            .child(div().min_w_0().truncate().child(label))
    }

    /// Pin, rename, move and close one tab of the shown workspace. Sidebar
    /// rows keep Move up / Move down; horizontal tabs use `compact` to omit
    /// them.
    pub(super) fn tab_actions_menu(
        menu: PopupMenu,
        weak: WeakEntity<Self>,
        tab: TabMenu,
        cx: &App,
    ) -> PopupMenu {
        let TabMenu {
            space,
            id,
            can_rename,
            pinned,
            can_up,
            can_down,
            compact,
            on_server,
        } = tab;
        let (pin, rename, up, down, leave, close) = (
            weak.clone(),
            weak.clone(),
            weak.clone(),
            weak.clone(),
            weak.clone(),
            weak,
        );
        let mut menu = menu
            .item(
                PopupMenuItem::new(if pinned {
                    language::text(cx, "workspace.tabs.unpin")
                } else {
                    language::text(cx, "workspace.tabs.pin")
                })
                .icon(Icon::new(if pinned {
                    IconName::PinOff
                } else {
                    IconName::Pin
                }))
                .on_click(move |_, _, cx| {
                    let _ = pin.update(cx, |this, cx| this.toggle_tab_pin(space, id, cx));
                }),
            )
            .item(
                PopupMenuItem::new(language::text(cx, "workspace.menu.rename"))
                    .icon(Icon::new(IconName::Pencil))
                    // Renaming needs a live session, which an unbuilt tab
                    // doesn't have (and building it just to rename isn't worth it).
                    .disabled(!can_rename)
                    .on_click(move |_, window, cx| {
                        let _ = rename.update(cx, |this, cx| {
                            if let Some(i) = this
                                .space()
                                .and_then(|s| s.tabs.iter().position(|t| t.id == id))
                            {
                                this.start_tab_rename(i, window, cx);
                            }
                        });
                    }),
            );
        if !compact {
            menu = menu
                .separator()
                .item(
                    PopupMenuItem::new(language::text(cx, "workspace.tabs.move_up"))
                        .icon(Icon::new(IconName::ArrowUp))
                        .disabled(!can_up)
                        .on_click(move |_, _, cx| {
                            let _ = up.update(cx, |this, cx| this.move_tab_by(space, id, -1, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new(language::text(cx, "workspace.tabs.move_down"))
                        .icon(Icon::new(IconName::ArrowDown))
                        .disabled(!can_down)
                        .on_click(move |_, _, cx| {
                            let _ = down.update(cx, |this, cx| this.move_tab_by(space, id, 1, cx));
                        }),
                );
        }
        menu = menu.separator();
        if on_server {
            menu = menu.item(
                PopupMenuItem::new(language::text(cx, "workspace.tabs.leave_running"))
                    .icon(Icon::new(IconName::Unlink))
                    .on_click(move |_, window, cx| {
                        let _ = leave.update(cx, |this, cx| {
                            this.leave_tab_running(space, id, window, cx);
                        });
                    }),
            );
        }
        menu.item(
            PopupMenuItem::new(language::text(cx, "workspace.tabs.close"))
                .icon(Icon::new(IconName::X))
                .on_click(move |_, window, cx| {
                    let _ = close.update(cx, |this, cx| {
                        this.close_tab_by_id(id, window, cx);
                    });
                }),
        )
    }

    /// Right-click on empty space of the tab area: create a workspace or
    /// switch between horizontal and vertical tabs.
    pub(super) fn empty_area_menu(
        menu: PopupMenu,
        weak: WeakEntity<Self>,
        layout: TabLayout,
        compact: bool,
        cx: &App,
    ) -> PopupMenu {
        let new_space = weak.clone();
        let menu = menu
            .item(
                PopupMenuItem::new(language::text(cx, "workspace.menu.new_workspace"))
                    .icon(Icon::new(IconName::FolderPlus))
                    .on_click(move |_, window, cx| {
                        let _ = new_space
                            .update(cx, |this, cx| this.open_workspace_switcher(window, cx));
                    }),
            )
            .separator();
        Self::tab_placement_menu(menu, layout, compact, weak, cx)
    }

    // ── Tab multi-selection ───────────────────────────────────────────────

    pub(super) fn is_tab_selected(&self, space: usize, id: usize) -> bool {
        self.tab_selection
            .as_ref()
            .filter(|s| s.space == space)
            .is_some_and(|s| s.selected.contains(&id))
    }

    pub(super) fn selected_tab_ids(&self, space: usize) -> Vec<usize> {
        self.tab_selection
            .as_ref()
            .filter(|s| s.space == space)
            .map(|s| s.selected.iter().copied().collect())
            .unwrap_or_default()
    }

    pub(super) fn clear_tab_selection(&mut self, cx: &mut Context<Self>) {
        if self.tab_selection.take().is_some() {
            cx.notify();
        }
    }

    /// Drop selected ids that no longer exist in their workspace; a closed
    /// anchor falls back to the shown tab. Call after anything that may have
    /// removed tabs.
    pub(super) fn prune_tab_selection(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.tab_selection.as_ref() else {
            return;
        };
        let pruned = self.spaces.get(sel.space).and_then(|space| {
            let existing: Vec<usize> = space.tabs.iter().map(|t| t.id).collect();
            let active = space.tabs.get(space.active).map(|t| t.id);
            pruned_selection(sel, &existing, active)
        });
        self.tab_selection = pruned;
        cx.notify();
    }

    /// A left click on a tab of the shown workspace. Modifiers decide before
    /// the click count, so a Cmd/Ctrl/Shift double-click never renames.
    /// `visible` are the tab ids shown (the sidebar's search filter), for
    /// range selection; `None` means every tab of the workspace.
    pub(super) fn on_tab_click(
        &mut self,
        index: usize,
        event: &ClickEvent,
        visible: Option<Vec<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gentle_core::workspaces::TabClick;
        let platform = platform_select_modifier(event, cx);
        let shift = event.modifiers().shift;
        match gentle_core::workspaces::tab_click_action(event.click_count(), platform, shift) {
            TabClick::Rename => self.start_tab_rename(index, window, cx),
            TabClick::Ignore => {}
            TabClick::Select | TabClick::Activate => {
                self.apply_tab_click(index, platform, shift, visible.as_deref(), window, cx)
            }
        }
    }

    /// Apply a click on tab `index` of the shown workspace to the selection
    /// (and show the tab on an ordinary click).
    pub(super) fn apply_tab_click(
        &mut self,
        index: usize,
        platform: bool,
        shift: bool,
        visible: Option<&[usize]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let space = self.current;
        let Some(tab_id) = self.space().and_then(|s| s.tabs.get(index)).map(|t| t.id) else {
            return;
        };
        let tabs: Vec<usize> = match visible {
            Some(visible) => visible.to_vec(),
            None => self.spaces[space].tabs.iter().map(|t| t.id).collect(),
        };
        let (selected, anchor) = self
            .tab_selection
            .as_ref()
            .filter(|s| s.space == space)
            .map(|s| {
                (
                    s.selected.iter().copied().collect::<Vec<_>>(),
                    Some(s.anchor),
                )
            })
            .unwrap_or_default();
        let update =
            gentle_core::workspaces::select_tab(&tabs, &selected, anchor, tab_id, platform, shift);
        // An ordinary click empties the selection but keeps the clicked tab as
        // the anchor, so a later Shift-click selects a range from it.
        self.tab_selection = Some(TabSelection {
            space,
            anchor: update.anchor.unwrap_or(tab_id),
            selected: update.selected.iter().copied().collect(),
        });
        if update.activate {
            self.activate(index, window, cx);
        }
        cx.notify();
    }

    /// Pin or unpin every selected tab of `space`. The decision is
    /// deterministic: if any selected tab is unpinned, pin all of them;
    /// otherwise unpin all of them.
    pub(super) fn toggle_selected_tab_pins(
        &mut self,
        space: usize,
        ids: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        self.with_reordered_tabs(space, |tabs| pin_tabs(tabs, &ids), cx);
    }

    /// Close every selected tab of `space`. Built tabs follow the existing
    /// confirmation rules; unbuilt tabs close without confirmation and are
    /// never built.
    pub(super) fn close_selected_tabs(
        &mut self,
        space: usize,
        ids: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space_ref) = self.spaces.get(space) else {
            return;
        };
        let mut built_leaves: Vec<PaneId> = Vec::new();
        let mut to_close: Vec<usize> = Vec::new();
        for tab in &space_ref.tabs {
            if ids.contains(&tab.id) {
                to_close.push(tab.id);
                if tab.is_built() {
                    built_leaves.extend(tab.leaves());
                }
            }
        }
        if to_close.is_empty() {
            return;
        }

        let unsaved = self.unsaved_titles(built_leaves.clone(), cx);
        let busy = self.busy_titles(built_leaves, cx);

        if unsaved.is_empty() && busy.is_empty() {
            self.close_tab_ids_now(space, &to_close, window, cx);
        } else {
            self.confirm_close(unsaved, busy, window, cx, move |this, window, cx| {
                // Recompute which selected tabs still exist; the dialog may
                // have stayed open across other changes.
                let mut remaining: Vec<usize> = Vec::new();
                if let Some(s) = this.spaces.get(space) {
                    for tab in &s.tabs {
                        if ids.contains(&tab.id) {
                            remaining.push(tab.id);
                        }
                    }
                }
                this.close_tab_ids_now(space, &remaining, window, cx);
            });
        }
    }

    /// Remember every close of a batch (`(index, built)` per tab) so reopen
    /// can undo it, lowest index last pushed so it reopens first.
    pub(super) fn remember_closes(&mut self, space: usize, removals: &[(usize, bool)], cx: &App) {
        let order = gentle_core::workspaces::close_stack_order(
            &removals.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        );
        for idx in &order {
            let Some(is_built) = removals.iter().find(|(i, _)| i == idx).map(|(_, b)| *b) else {
                continue;
            };
            let Some(tab) = self.spaces.get(space).and_then(|s| s.tabs.get(*idx)) else {
                continue;
            };
            if is_built {
                let leaves = tab.leaves();
                self.remember_close(space, *idx, &leaves, cx);
            } else if let Some(saved) = tab.state.unbuilt().cloned() {
                let title = saved
                    .layout
                    .leaves()
                    .get(
                        saved
                            .focused
                            .min(saved.layout.leaves().len().saturating_sub(1)),
                    )
                    .map(|pane| super::sidebars::saved_title(pane, cx))
                    .unwrap_or_default();
                if let Some(closed) =
                    closed::Closed::unbuilt(space, tab.id, *idx, tab.pinned, saved, title)
                {
                    if self.closed.len() == closed::KEEP {
                        self.closed.remove(0);
                    }
                    self.closed.push(closed);
                }
            }
        }
    }

    /// Close a set of tabs by id, built or unbuilt, in one batch.
    fn close_tab_ids_now(
        &mut self,
        space: usize,
        ids: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space_ref) = self.spaces.get(space) else {
            return;
        };
        let mut removals: Vec<(usize, bool)> = Vec::new();
        for (i, tab) in space_ref.tabs.iter().enumerate() {
            if ids.contains(&tab.id) {
                removals.push((i, tab.is_built()));
            }
        }
        if removals.is_empty() {
            return;
        }

        let original_len = space_ref.tabs.len();
        let original_active = space_ref.active;

        self.remember_closes(space, &removals, cx);

        // Remove from highest index to lowest so indices stay valid.
        let indices: Vec<usize> = removals.iter().map(|(i, _)| *i).collect();
        for idx in gentle_core::workspaces::close_stack_order(&indices) {
            let tab = self.spaces[space].tabs.remove(idx);
            if tab.is_built() {
                for pane in tab.leaves() {
                    self.drop_pane(pane, cx);
                }
            } else if let Some(saved) = tab.state.unbuilt() {
                super::panes::close_unbuilt_agents(saved, cx);
            }
        }

        self.finish_multi_tab_close(space, original_len, original_active, &removals, window, cx);
    }

    fn finish_multi_tab_close(
        &mut self,
        space: usize,
        original_len: usize,
        original_active: usize,
        removals: &[(usize, bool)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed: Vec<usize> = removals.iter().map(|(i, _)| *i).collect();
        self.spaces[space].active =
            gentle_core::workspaces::active_after_removals(original_len, original_active, &removed);
        self.prune_tab_selection(cx);
        self.announce_close(window, cx);
        if self.spaces[space].tabs.is_empty() {
            // Kept, the shown workspace gets a fresh agent tab.
            self.after_last_tab(space, window, cx, |this, space, window, cx| {
                if space == this.current
                    && let Some(root) = this
                        .space()
                        .filter(|s| s.tabs.is_empty())
                        .map(|s| s.root.clone())
                {
                    this.open_tab(PaneKind::Agent, root, None, None, window, cx);
                    this.save_now(cx);
                }
            });
            self.schedule_save(cx);
            cx.notify();
        } else if space == self.current {
            self.activate(self.spaces[space].active, window, cx);
        } else {
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Build the multi-tab context menu for a selection of 2+ tabs.
    pub(super) fn multi_tab_actions_menu(
        menu: PopupMenu,
        weak: WeakEntity<Self>,
        selection: MultiTabMenu,
        cx: &App,
    ) -> PopupMenu {
        let MultiTabMenu {
            space,
            ids,
            any_unpinned,
            count,
        } = selection;
        let pin_ids = ids.clone();
        let close_ids = ids;
        let pin = weak.clone();
        let close = weak;
        let pin_label = format!(
            "{} {count} {}",
            if any_unpinned {
                language::text(cx, "workspace.tabs.pin_count.prefix")
            } else {
                language::text(cx, "workspace.tabs.unpin_count.prefix")
            },
            language::text(cx, "workspace.tabs.other")
        );
        menu.item(
            PopupMenuItem::new(pin_label.clone())
                .icon(Icon::new(if any_unpinned {
                    IconName::Pin
                } else {
                    IconName::PinOff
                }))
                .on_click(move |_, _, cx| {
                    let _ = pin.update(cx, |this, cx| {
                        this.toggle_selected_tab_pins(space, pin_ids.clone(), cx)
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new(format!(
                "{} {count} {}",
                language::text(cx, "workspace.tabs.close_count.prefix"),
                language::text(cx, "workspace.tabs.other")
            ))
            .icon(Icon::new(IconName::X))
            .on_click(move |_, window, cx| {
                let _ = close.update(cx, |this, cx| {
                    this.close_selected_tabs(space, close_ids.clone(), window, cx)
                });
            }),
        )
    }
}

/// A multi-selection of tabs shown in the context menu.
pub(super) struct MultiTabMenu {
    pub space: usize,
    pub ids: Vec<usize>,
    pub any_unpinned: bool,
    pub count: usize,
}

/// The tab a [`Workspace::tab_actions_menu`] acts on, and which moves it allows.
#[derive(Clone, Copy)]
pub(super) struct TabMenu {
    /// The workspace the tab belongs to (not always the shown one).
    pub space: usize,
    pub id: usize,
    /// Rename needs a live agent session: the tab is built, an agent, and in
    /// the shown workspace.
    pub can_rename: bool,
    pub pinned: bool,
    pub can_up: bool,
    pub can_down: bool,
    /// Horizontal tabs omit Move up / Move down.
    pub compact: bool,
    /// It has an agent a server runs: Leave running in background.
    pub on_server: bool,
}

/// Apply `change` to the space's tabs; the active tab stays the same tab.
fn reorder_keeping_active(space: &mut Space, change: impl FnOnce(&mut Vec<Tab>)) {
    let active = space.tabs.get(space.active).map(|tab| tab.id);
    change(&mut space.tabs);
    if let Some(active) = active {
        space.active = space
            .tabs
            .iter()
            .position(|tab| tab.id == active)
            .unwrap_or(0);
    }
}

/// Flip tab `id`'s pin; it goes to the end of the pinned group, or, when
/// unpinned, to the start of the rest.
fn toggle_pin(tabs: &mut Vec<Tab>, id: usize) {
    let Some(index) = tabs.iter().position(|tab| tab.id == id) else {
        return;
    };
    let mut tab = tabs.remove(index);
    tab.pinned = !tab.pinned;
    let boundary = tabs.iter().take_while(|t| t.pinned).count();
    tabs.insert(boundary, tab);
}

/// Swap tab `id` with its neighbour in `direction`, never across the pinned
/// boundary.
fn move_by(tabs: &mut [Tab], id: usize, direction: isize) {
    let Some(index) = tabs.iter().position(|tab| tab.id == id) else {
        return;
    };
    let Some(target) = index.checked_add_signed(direction) else {
        return;
    };
    if target < tabs.len() && tabs[index].pinned == tabs[target].pinned {
        tabs.swap(index, target);
    }
}

/// Pin or unpin `ids` together: if any is unpinned they all get pinned,
/// otherwise they all get unpinned. Pinned tabs stay ahead, each group in
/// its previous order.
fn pin_tabs(tabs: &mut Vec<Tab>, ids: &[usize]) {
    let Some(pinned) = gentle_core::workspaces::pin_state_for_selection(
        |id| tabs.iter().any(|t| t.id == id && t.pinned),
        ids,
    ) else {
        return;
    };
    for tab in tabs.iter_mut().filter(|t| ids.contains(&t.id)) {
        tab.pinned = pinned;
    }
    let (mut ahead, rest): (Vec<Tab>, Vec<Tab>) = tabs.drain(..).partition(|t| t.pinned);
    ahead.extend(rest);
    *tabs = ahead;
}

/// The selection with its workspace index changed to `space`; none when the
/// workspace is gone.
pub(super) fn remap_selection_space(
    selection: Option<TabSelection>,
    space: Option<usize>,
) -> Option<TabSelection> {
    let mut selection = selection?;
    selection.space = space?;
    Some(selection)
}

/// The selection restricted to the tabs that still exist (`existing`, in
/// order). A closed anchor falls back to the shown tab (`active`).
fn pruned_selection(
    selection: &TabSelection,
    existing: &[usize],
    active: Option<usize>,
) -> Option<TabSelection> {
    let anchor = if existing.contains(&selection.anchor) {
        selection.anchor
    } else {
        active?
    };
    Some(TabSelection {
        space: selection.space,
        anchor,
        selected: selection
            .selected
            .iter()
            .copied()
            .filter(|id| existing.contains(id))
            .collect(),
    })
}

/// Whether `cwd` is `folder` or inside it, as given or once both resolve
/// symlinks (`/tmp` is `/private/tmp` on macOS).
fn inside(cwd: &Path, folder: &Path) -> bool {
    cwd.starts_with(folder)
        || match (std::fs::canonicalize(cwd), std::fs::canonicalize(folder)) {
            (Ok(cwd), Ok(folder)) => cwd.starts_with(folder),
            _ => false,
        }
}

impl Workspace {
    /// Tabs, in every workspace, with a pane working in `folder` or below
    /// it (an agent's or a terminal's folder, a file's): `(workspace, tab
    /// id, that pane's title)`. Tabs not shown yet count by their saved panes.
    fn tabs_in_folder(&self, folder: &Path, cx: &App) -> Vec<(usize, usize, SharedString)> {
        let mut found = Vec::new();
        for (space, entry) in self.spaces.iter().enumerate() {
            for tab in &entry.tabs {
                let title = match tab.state.unbuilt() {
                    Some(saved) => saved
                        .layout
                        .leaves()
                        .iter()
                        .find(|pane| inside(&pane.cwd, folder))
                        .map(|pane| super::sidebars::saved_title(pane, cx)),
                    None => tab
                        .leaves()
                        .iter()
                        .filter_map(|id| self.panes.get(id))
                        .find(|pane| inside(&self.pane_cwd(pane, cx), folder))
                        .map(|pane| pane.title.clone()),
                };
                if let Some(title) = title {
                    found.push((space, tab.id, title));
                }
            }
        }
        found
    }

    /// The titles of the tabs working in `folder` or below it, for a
    /// dialog that is about to delete it.
    pub fn tab_titles_in_folder(&self, folder: &Path, cx: &App) -> Vec<SharedString> {
        self.tabs_in_folder(folder, cx)
            .into_iter()
            .map(|(_, _, title)| title)
            .collect()
    }

    /// Close every tab working in `folder` or below it, asking first about
    /// agents at work and unsaved files as any close does, then run `then`
    /// (which deletes the folder). Cancelling keeps every tab and never
    /// runs `then`.
    pub fn close_tabs_in_folder_then(
        &mut self,
        folder: &Path,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs: Vec<(usize, usize)> = self
            .tabs_in_folder(folder, cx)
            .into_iter()
            .map(|(space, id, _)| (space, id))
            .collect();
        let leaves: Vec<PaneId> = tabs
            .iter()
            .filter_map(|(space, id)| self.spaces[*space].tabs.iter().find(|t| t.id == *id))
            .flat_map(Tab::leaves)
            .collect();
        let unsaved = self.unsaved_titles(leaves.clone(), cx);
        let busy = self.busy_titles(leaves, cx);
        let close = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            for space in 0..this.spaces.len() {
                let ids: Vec<usize> = tabs
                    .iter()
                    .filter(|(s, _)| *s == space)
                    .map(|(_, id)| *id)
                    .collect();
                if !ids.is_empty() {
                    this.close_tab_ids_now(space, &ids, window, cx);
                }
            }
        };
        if unsaved.is_empty() && busy.is_empty() {
            close(self, window, cx);
            then(window, cx);
            return;
        }
        let then = std::cell::RefCell::new(Some(then));
        self.confirm_close(unsaved, busy, window, cx, move |this, window, cx| {
            close(this, window, cx);
            if let Some(then) = then.borrow_mut().take() {
                then(window, cx);
            }
        });
    }
}

/// Transfer ownership of a tab, preserving its identity and pinned order.
fn transfer_tab(spaces: &mut [Space], from: usize, to: usize, id: usize) -> Option<usize> {
    if from == to || from >= spaces.len() || to >= spaces.len() {
        return None;
    }
    let index = spaces[from].tabs.iter().position(|tab| tab.id == id)?;
    let tab = spaces[from].tabs.remove(index);
    after_removal(&mut spaces[from], index);
    let target = &mut spaces[to];
    let insert = if tab.pinned {
        target.tabs.iter().take_while(|tab| tab.pinned).count()
    } else {
        target.tabs.len()
    };
    reorder_keeping_active(target, |tabs| tabs.insert(insert, tab));
    Some(insert)
}

/// Remember the shown tab before `index` replaces it.
pub(super) fn record_previous(space: &mut Space, index: usize) {
    if index != space.active
        && let Some(shown) = space.tabs.get(space.active)
    {
        space.previous = Some(shown.id);
    }
}

/// Keep the selected tab after removal. If the selected tab closed, go back
/// to the one shown before it, or else to its neighbour.
pub(super) fn after_removal(space: &mut Space, index: usize) {
    if index == space.active
        && let Some(previous) = space
            .previous
            .and_then(|id| space.tabs.iter().position(|t| t.id == id))
    {
        space.active = previous;
        return;
    }
    let active = space.active - usize::from(index < space.active);
    space.active = active.min(space.tabs.len().saturating_sub(1));
}

/// A menu entry with the keys bound to `action` on its right, read when the
/// menu opens (`ui::action_keys`).
pub(super) fn keyed_menu_item(label: String, action: &'static dyn Action) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        h_flex()
            .w_full()
            .gap_3()
            .justify_between()
            .child(label.clone())
            .when_some(ui::action_keys(action, None, cx), |d, keys| {
                d.child(div().text_xs().text_color(ui::muted()).child(keys))
            })
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::PathBuf;

    use super::{
        Space, Tab, TabState, after_removal, move_by, pin_tabs, pruned_selection, record_previous,
        remap_selection_space, reorder_keeping_active, toggle_pin,
    };
    use crate::features::workspaces::{SavedPane, SavedTab};
    use crate::shared::pane::{PaneKind, PaneTree};

    fn unbuilt(id: usize, pinned: bool) -> Tab {
        Tab {
            id,
            pinned,
            state: TabState::Unbuilt(SavedTab {
                stamps: Default::default(),
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Terminal,
                    cwd: PathBuf::from("/x"),
                    path: None,
                    session: None,
                    title: None,
                    served: None,
                }),
                pinned,
                focused: 0,
            }),
        }
    }

    fn ids(tabs: &[Tab]) -> Vec<usize> {
        tabs.iter().map(|t| t.id).collect()
    }

    #[test]
    fn transfer_preserves_identity_pin_and_source_selection() {
        let mut spaces = [
            Space::new("a".into(), PathBuf::from("/a")),
            Space::new("b".into(), PathBuf::from("/b")),
        ];
        spaces[0].tabs = vec![unbuilt(1, true), unbuilt(2, false)];
        spaces[0].active = 1;
        spaces[1].tabs = vec![unbuilt(3, true), unbuilt(4, false)];
        spaces[1].active = 1;
        assert_eq!(super::transfer_tab(&mut spaces, 0, 1, 1), Some(1));
        assert_eq!(ids(&spaces[0].tabs), [2]);
        assert_eq!(spaces[0].active, 0);
        assert_eq!(ids(&spaces[1].tabs), [3, 1, 4]);
        assert_eq!(spaces[1].tabs[spaces[1].active].id, 4);
        assert!(spaces[1].tabs[1].pinned);
        assert_eq!(super::transfer_tab(&mut spaces, 0, 1, 2), Some(3));
        assert!(spaces[0].tabs.is_empty());
        assert_eq!(spaces[0].active, 0);
    }

    #[test]
    fn closing_above_the_active_tab_keeps_it_selected() {
        let mut space = Space::new("w".into(), PathBuf::from("/w"));
        space.tabs = vec![unbuilt(1, false), unbuilt(2, false), unbuilt(3, false)];
        space.active = 1;
        space.tabs.remove(0);
        after_removal(&mut space, 0);
        assert_eq!(ids(&space.tabs), [2, 3]);
        assert_eq!(space.tabs[space.active].id, 2);
    }

    #[test]
    fn closing_the_last_active_tab_clamps_active() {
        let mut space = Space::new("w".into(), PathBuf::from("/w"));
        space.tabs = vec![unbuilt(1, false), unbuilt(2, false)];
        space.active = 1;
        space.tabs.remove(1);
        after_removal(&mut space, 1);
        assert_eq!(ids(&space.tabs), [1]);
        assert_eq!(space.active, 0);
    }

    /// Pinning and unpinning work on tabs that were never built, keeping
    /// pins ahead of the rest.
    #[test]
    fn pin_moves_an_unbuilt_tab_across_the_pinned_group() {
        let mut tabs = vec![unbuilt(1, true), unbuilt(2, false), unbuilt(3, false)];
        toggle_pin(&mut tabs, 3);
        assert_eq!(ids(&tabs), [1, 3, 2]);
        assert!(tabs[1].pinned);
        toggle_pin(&mut tabs, 1);
        assert_eq!(ids(&tabs), [3, 1, 2]);
        assert!(!tabs[1].pinned);
        toggle_pin(&mut tabs, 99);
        assert_eq!(ids(&tabs), [3, 1, 2]);
    }

    /// Moving swaps neighbours of the same group only, and stops at the ends.
    #[test]
    fn move_swaps_within_a_group_and_stops_at_edges() {
        let mut tabs = vec![unbuilt(1, true), unbuilt(2, false), unbuilt(3, false)];
        move_by(&mut tabs, 2, -1);
        assert_eq!(ids(&tabs), [1, 2, 3], "no crossing the pinned boundary");
        move_by(&mut tabs, 2, 1);
        assert_eq!(ids(&tabs), [1, 3, 2]);
        move_by(&mut tabs, 2, 1);
        assert_eq!(ids(&tabs), [1, 3, 2], "no move past the end");
        move_by(&mut tabs, 1, -1);
        assert_eq!(ids(&tabs), [1, 3, 2], "no move before the start");
    }

    /// Reordering a workspace's tabs never changes which tab is the active one.
    #[test]
    fn reordering_keeps_the_active_tab() {
        let mut space = Space::new("w".into(), PathBuf::from("/w"));
        space.tabs = vec![unbuilt(1, false), unbuilt(2, false), unbuilt(3, false)];
        space.active = 2;
        reorder_keeping_active(&mut space, |tabs| move_by(tabs, 3, -1));
        assert_eq!(ids(&space.tabs), [1, 3, 2]);
        assert_eq!(space.tabs[space.active].id, 3);
        reorder_keeping_active(&mut space, |tabs| toggle_pin(tabs, 2));
        assert_eq!(space.tabs[space.active].id, 3);
    }

    #[test]
    fn pin_tabs_pins_all_when_any_is_unpinned_and_keeps_groups_ordered() {
        let mut tabs = vec![
            unbuilt(1, false),
            unbuilt(2, true),
            unbuilt(3, false),
            unbuilt(4, true),
        ];
        pin_tabs(&mut tabs, &[2, 3]);
        assert_eq!(ids(&tabs), [2, 3, 4, 1]);
        assert!(tabs.iter().take(3).all(|t| t.pinned));
        assert!(!tabs[3].pinned);
        // All selected are pinned now: the same selection unpins together.
        pin_tabs(&mut tabs, &[2, 3]);
        assert_eq!(ids(&tabs), [4, 2, 3, 1]);
        assert!(tabs[0].pinned);
        assert!(tabs.iter().skip(1).all(|t| !t.pinned));
        // Unknown or empty selections change nothing.
        pin_tabs(&mut tabs, &[]);
        assert_eq!(ids(&tabs), [4, 2, 3, 1]);
    }

    #[test]
    fn pin_tabs_through_the_reorder_path_keeps_the_shown_tab() {
        let mut space = Space::new("w".into(), PathBuf::from("/w"));
        space.tabs = vec![unbuilt(1, false), unbuilt(2, false), unbuilt(3, false)];
        space.active = 2;
        reorder_keeping_active(&mut space, |tabs| pin_tabs(tabs, &[2, 3]));
        assert_eq!(ids(&space.tabs), [2, 3, 1]);
        assert_eq!(space.tabs[space.active].id, 3);
    }

    fn selection(space: usize, anchor: usize, selected: &[usize]) -> TabSelection {
        TabSelection {
            space,
            anchor,
            selected: selected.iter().copied().collect(),
        }
    }

    #[test]
    fn selection_follows_its_workspace_or_goes_with_it() {
        let moved = remap_selection_space(Some(selection(2, 7, &[7, 8])), Some(0)).unwrap();
        assert_eq!(moved.space, 0);
        assert_eq!(moved.selected.len(), 2);
        assert!(remap_selection_space(Some(selection(2, 7, &[7])), None).is_none());
        assert!(remap_selection_space(None, Some(1)).is_none());
    }

    #[test]
    fn pruning_keeps_what_exists_and_falls_back_to_the_shown_tab() {
        let sel = selection(0, 1, &[1, 2, 3]);
        let kept = pruned_selection(&sel, &[1, 3, 4], Some(4)).unwrap();
        assert_eq!(kept.anchor, 1);
        assert_eq!(kept.selected, [1, 3].into_iter().collect());
        // The anchor closed: the shown tab takes over; the selection stays.
        let moved = pruned_selection(&sel, &[2, 3, 4], Some(4)).unwrap();
        assert_eq!(moved.anchor, 4);
        assert_eq!(moved.selected, [2, 3].into_iter().collect());
        // Nothing left to anchor on.
        assert!(pruned_selection(&sel, &[], None).is_none());
    }

    // ── Headless: the real workspace operations ───────────────────────────

    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    use gentle_core::workspaces::LastTabClose;
    use gpui_kit::component::Theme;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::input::InputState;
    use gpui_kit::component::scroll::ScrollbarMode;
    use gpui_kit::{
        AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, ParentElement as _,
        Render, Styled as _, Task, TestAppContext, VisualTestContext, Window, WindowOptions, div,
        point, px, size,
    };

    use super::super::{
        DevicePanel, Invisible, Music, Notices, Pane, PaneFactories, PaneItem, TabLayout,
        TabSelection, Workspace,
    };

    use crate::features::settings::SettingsView;
    use crate::features::workspace::Overlay;

    /// Draws a screen in a window of its own, as the workspace would.
    struct Shown(Entity<SettingsView>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
    }

    /// The Configuration body shows the window's scrollbar: a press near the
    /// bottom of its track scrolls the page.
    #[gpui::test]
    fn settings_body_scrolls_from_its_scrollbar(cx: &mut TestAppContext) {
        let captured = Rc::new(RefCell::new(None));
        let out = captured.clone();
        with_workspace(cx, vec![space_with("A", &[1])], 0, move |ws, window, cx| {
            crate::shared::themes::init(cx);
            ws.open_settings(window, cx);
            let Some((Overlay::Settings(view), _)) = &ws.overlay else {
                panic!("Configuration must open from the workspace");
            };
            *out.borrow_mut() = Some(view.clone());
        });
        let view = captured.borrow_mut().take().unwrap();
        cx.update(|cx| Theme::set_scrollbar_mode(ScrollbarMode::Always, cx));
        let shown = view.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        cx.simulate_resize(size(px(900.), px(420.)));
        draw(cx);
        assert_eq!(cx.update(|_, cx| view.read(cx).body_offset().y), px(0.));

        let body = cx.debug_bounds("settings-body").expect("drawn");
        let at = point(body.right() - px(6.), body.bottom() - px(8.));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        draw(cx);
        let offset = cx.update(|_, cx| view.read(cx).body_offset().y);
        assert!(offset < px(0.), "{offset:?}");
    }

    /// Appearance unfolds into its sections in the rail: each is a page of
    /// its own, under a breadcrumb; leaving Appearance folds them away.
    #[gpui::test]
    fn appearance_unfolds_into_its_sections(cx: &mut TestAppContext) {
        let captured = Rc::new(RefCell::new(None));
        let out = captured.clone();
        with_workspace(cx, vec![space_with("A", &[1])], 0, move |ws, window, cx| {
            crate::shared::themes::init(cx);
            ws.open_settings(window, cx);
            let Some((Overlay::Settings(view), _)) = &ws.overlay else {
                panic!("Configuration must open from the workspace");
            };
            *out.borrow_mut() = Some(view.clone());
        });
        let view = captured.borrow_mut().take().unwrap();
        let shown = view.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        cx.simulate_resize(size(px(1200.), px(800.)));
        draw(cx);
        let drawn = |cx: &mut VisualTestContext, selector: &'static str| {
            draw(cx);
            cx.debug_bounds(selector).is_some()
        };
        let click = |cx: &mut VisualTestContext, selector: &'static str| {
            let at = cx.debug_bounds(selector).expect(selector).center();
            cx.simulate_click(at, Modifiers::default());
            draw(cx);
        };
        // It opens on General, unfolded: its first page under a breadcrumb.
        assert!(drawn(cx, "settings-nav-general-shell"));
        assert!(drawn(cx, "settings-breadcrumb"), "General / Gentle Shell");
        assert!(
            !drawn(cx, "settings-nav-appearance-themes"),
            "Appearance folded"
        );

        click(cx, "settings-nav-appearance");
        assert!(drawn(cx, "settings-nav-appearance-themes"), "unfolded");
        assert!(!drawn(cx, "settings-nav-general-shell"), "General folded");

        click(cx, "settings-nav-appearance-themes");
        assert!(drawn(cx, "settings-active-theme"), "the Themes page");

        // A category of one page is a page itself: no breadcrumb. With
        // Appearance unfolded the rail scrolls; Extensions is below.
        let rail = cx.debug_bounds("settings-nav-general").expect("the rail");
        cx.simulate_event(gpui_kit::ScrollEvent {
            position: rail.center(),
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-400.))),
            ..Default::default()
        });
        draw(cx);
        click(cx, "settings-nav-extensions");
        assert!(!drawn(cx, "settings-nav-appearance-themes"), "folded again");
        assert!(!drawn(cx, "settings-breadcrumb"));
    }

    /// A click anywhere on a shortcut's row waits for its new keys, as the
    /// pencil does; a disabled tool in the row keeps its click.
    #[gpui::test]
    fn clicking_a_shortcut_row_starts_changing_it(cx: &mut TestAppContext) {
        let captured = Rc::new(RefCell::new(None));
        let out = captured.clone();
        with_workspace(cx, vec![space_with("A", &[1])], 0, move |ws, window, cx| {
            crate::shared::themes::init(cx);
            ws.open_settings(window, cx);
            let Some((Overlay::Settings(view), _)) = &ws.overlay else {
                panic!("Configuration must open from the workspace");
            };
            *out.borrow_mut() = Some(view.clone());
        });
        let view = captured.borrow_mut().take().unwrap();
        let shown = view.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        cx.simulate_resize(size(px(1200.), px(800.)));
        draw(cx);
        let click = |cx: &mut VisualTestContext, selector: &'static str| {
            let at = cx.debug_bounds(selector).expect(selector).center();
            cx.simulate_click(at, Modifiers::default());
            draw(cx);
        };
        click(cx, "settings-nav-keyboard");
        click(cx, "settings-nav-keyboard-shortcuts");
        assert!(cx.debug_bounds("shortcut-capture").is_none());

        // Reset is off for a shortcut nobody changed: its click goes nowhere.
        click(cx, "shortcut-reset-gentle::ActivateTab1");
        assert!(
            cx.debug_bounds("shortcut-capture").is_none(),
            "a disabled tool's click must not reach the row"
        );

        click(cx, "shortcut-row-gentle::ActivateTab1");
        let row = cx
            .debug_bounds("shortcut-row-gentle::ActivateTab1")
            .expect("the row");
        let panel = cx
            .debug_bounds("shortcut-capture")
            .expect("the row waits for keys");
        // Right under the row it changes, not at the top of the list.
        assert!(panel.top() >= row.bottom(), "the box opens under the row");
        assert!(
            panel.top() - row.bottom() < px(24.),
            "the box sits next to its row"
        );
    }

    /// Showing another tab remembers the one shown before; showing the same
    /// tab again changes nothing.
    #[test]
    fn showing_another_tab_remembers_the_previous_one() {
        let mut space = space_with("a", &[1, 2, 3]);
        record_previous(&mut space, 2);
        assert_eq!(space.previous, Some(1));
        space.active = 2;
        record_previous(&mut space, 2);
        assert_eq!(space.previous, Some(1));
    }

    /// Closing the shown tab goes back to the tab shown before it, wherever
    /// it sits (tab 1 → new tab 3 → close it → tab 1, not tab 2).
    #[test]
    fn closing_the_shown_tab_returns_to_the_previous_one() {
        let mut space = space_with("a", &[1, 2, 3]);
        space.active = 2;
        space.previous = Some(1);
        space.tabs.remove(2);
        after_removal(&mut space, 2);
        assert_eq!(space.active, 0);
    }

    /// With no previous tab, or one already closed, its neighbour is shown
    /// as before.
    #[test]
    fn closing_the_shown_tab_without_a_previous_one_shows_its_neighbour() {
        let mut space = space_with("a", &[1, 2, 3]);
        space.active = 1;
        space.tabs.remove(1);
        after_removal(&mut space, 1);
        assert_eq!(space.active, 1);

        let mut space = space_with("a", &[1, 2, 3]);
        space.active = 2;
        space.previous = Some(9);
        space.tabs.remove(2);
        after_removal(&mut space, 2);
        assert_eq!(space.active, 1);
    }

    /// Closing a tab that isn't shown keeps the shown one.
    #[test]
    fn closing_another_tab_keeps_the_shown_one() {
        let mut space = space_with("a", &[1, 2, 3]);
        space.active = 2;
        space.previous = Some(1);
        space.tabs.remove(0);
        after_removal(&mut space, 0);
        assert_eq!(space.active, 1);
    }

    pub fn space_with(name: &str, ids: &[usize]) -> Space {
        let mut space = Space::new(name.into(), std::env::temp_dir());
        space.tabs = ids.iter().map(|id| unbuilt(*id, false)).collect();
        space
    }

    /// Runs `body` on a workspace with `spaces` shown at `current`, without
    /// startup, saving or a real PTY (terminals are inert views). The window
    /// has the app's root, so notifications show (and can be counted).
    pub(in crate::features::workspace) fn with_workspace(
        cx: &mut TestAppContext,
        spaces: Vec<Space>,
        current: usize,
        body: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        cx.update(gpui_kit::init);
        let built = Rc::new(RefCell::new(0usize));
        let counter = built.clone();
        let terminal = move |_cwd, _window: &mut Window, cx: &mut gpui_kit::App| {
            *counter.borrow_mut() += 1;
            PaneItem {
                kind: PaneKind::Terminal,
                view: cx.new(|_| Invisible).into(),
                focus: cx.focus_handle(),
                title: Rc::new(|_| "Terminal".into()),
                unsaved: None,
            }
        };
        let (handle, _) = cx
            .update(|cx| {
                cx.set_global(PaneFactories {
                    terminal: Some(Rc::new(terminal)),
                    ..Default::default()
                });
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    let view = cx.new(|_| Invisible);
                    cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
                })
            })
            .unwrap();
        cx.update(|cx| {
            handle
                .update(cx, |_, window, cx| {
                    let workspace = cx.new(|cx| Workspace {
                        spaces,
                        current,
                        panes: HashMap::new(),
                        next_id: 100,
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
                        closed: Vec::new(),
                        recent_folders: Vec::new(),
                        music: cx.new(|cx| Music::new(window, cx)),
                        devices: cx.new(DevicePanel::new),
                        focus: cx.focus_handle(),
                        right_sidebar_focus: cx.focus_handle(),
                    });
                    workspace.update(cx, |workspace, cx| body(workspace, window, cx));
                })
                .unwrap();
        });
    }

    #[gpui::test]
    fn empty_workspace_can_open_and_close_first_tab(cx: &mut TestAppContext) {
        with_workspace(
            cx,
            vec![space_with("A", &[]), space_with("B", &[])],
            0,
            |ws, window, cx| {
                ws.switch_workspace(1, window, cx);
                assert!(ws.space().unwrap().tabs.is_empty());
                ws.open_workspace_tab(1, PaneKind::Terminal, window, cx);
                assert_eq!(ws.space().unwrap().tabs.len(), 1);
                let pane = ws.focused_pane().unwrap();
                assert!(ws.panes.contains_key(&pane));
                ws.switch_workspace(0, window, cx);
                assert!(ws.space().unwrap().tabs.is_empty());
                assert!(ws.panes.contains_key(&pane));
                ws.switch_workspace(1, window, cx);
                assert_eq!(ws.focused_pane(), Some(pane));
                ws.close_tab_now(0, window, cx);
                assert!(ws.space().unwrap().tabs.is_empty());
                assert!(!ws.panes.contains_key(&pane));
            },
        );
    }

    #[gpui::test]
    fn close_tab_by_id_leaves_other_workspaces_and_tabs_untouched(cx: &mut TestAppContext) {
        with_workspace(
            cx,
            vec![space_with("A", &[1, 2]), space_with("B", &[3, 4, 5])],
            0,
            |ws, window, cx| {
                ws.close_tab_by_id(4, window, cx);
                assert_eq!(ws.current, 0);
                assert_eq!(ids(&ws.spaces[0].tabs), [1, 2]);
                assert_eq!(ids(&ws.spaces[1].tabs), [3, 5]);
                assert!(ws.spaces[1].tabs.iter().all(|tab| !tab.is_built()));
                assert_eq!(ws.closed.last().unwrap().tab, 4);

                // A stale click must not close the tab that filled its row.
                ws.close_tab_by_id(4, window, cx);
                assert_eq!(ids(&ws.spaces[1].tabs), [3, 5]);
            },
        );
    }

    fn choose_last_tab_close(choice: LastTabClose, cx: &mut gpui_kit::App) {
        cx.set_global(super::super::last_tab::Choice(choice));
    }

    #[gpui::test]
    fn closing_the_last_tab_closes_the_workspace_and_shows_the_previous_one(
        cx: &mut TestAppContext,
    ) {
        let mut spaces = vec![
            space_with("A", &[1]),
            space_with("B", &[2]),
            space_with("C", &[3]),
        ];
        spaces[1].last_active = 1;
        spaces[2].last_active = 2;
        with_workspace(cx, spaces, 0, |ws, window, cx| {
            choose_last_tab_close(LastTabClose::CloseWorkspace, cx);
            ws.close_tab_by_id(1, window, cx);
            let names: Vec<_> = ws.spaces.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, ["B", "C"]);
            assert_eq!(
                ws.space().unwrap().name,
                "C",
                "the one shown last, not the neighbour"
            );
            assert!(!window.has_active_dialog(cx));

            // A workspace that isn't shown closes too; the shown one stays shown.
            ws.close_tab_by_id(2, window, cx);
            let names: Vec<_> = ws.spaces.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, ["C"]);
            assert_eq!(ws.space().unwrap().name, "C");

            // The only workspace always stays.
            ws.close_tab_by_id(3, window, cx);
            assert_eq!(ws.spaces.len(), 1);
            assert!(ws.space().unwrap().tabs.is_empty());
            assert!(!window.has_active_dialog(cx));
        });
    }

    #[gpui::test]
    fn closing_the_last_tab_keeps_or_asks_as_chosen(cx: &mut TestAppContext) {
        with_workspace(
            cx,
            vec![space_with("A", &[1, 2]), space_with("B", &[3])],
            0,
            |ws, window, cx| {
                choose_last_tab_close(LastTabClose::KeepOpen, cx);
                ws.close_tab_by_id(3, window, cx);
                assert_eq!(ws.spaces.len(), 2);
                assert!(ws.spaces[1].tabs.is_empty());
                assert!(!window.has_active_dialog(cx));

                choose_last_tab_close(LastTabClose::Ask, cx);
                // Not the last tab: nothing to ask.
                ws.close_tab_by_id(1, window, cx);
                assert!(!window.has_active_dialog(cx));
                ws.close_tab_by_id(2, window, cx);
                assert!(window.has_active_dialog(cx));
                assert_eq!(ws.spaces.len(), 2, "nothing closes before the answer");
            },
        );
    }

    /// Quitting closes at once with nothing to lose, and asks otherwise.
    #[gpui::test]
    fn quitting_asks_only_when_something_would_be_lost(cx: &mut TestAppContext) {
        with_workspace(cx, vec![space_with("A", &[])], 0, |ws, window, cx| {
            assert!(ws.may_close(window, cx));
            assert!(!window.has_active_dialog(cx));
            let item = PaneItem {
                kind: PaneKind::File,
                view: cx.new(|_| Invisible).into(),
                focus: cx.focus_handle(),
                title: Rc::new(|_| "notes.md".into()),
                unsaved: Some(Rc::new(|_| true)),
            };
            ws.panes.insert(
                1,
                Pane {
                    item,
                    session: None,
                    cwd: std::env::temp_dir(),
                    path: None,
                    session_file: None,
                    conversation: 0,
                    title: "notes.md".into(),
                    running: false,
                    needs_you: false,
                    todo: None,
                    _subscriptions: Vec::new(),
                },
            );
            assert!(!ws.may_close(window, cx));
            assert!(window.has_active_dialog(cx));
        });
    }

    /// Removing a worktree first closes the tabs working in it, in every
    /// workspace, built or not; a sibling folder with a longer name stays.
    #[gpui::test]
    fn closing_the_tabs_in_a_folder_before_deleting_it(cx: &mut TestAppContext) {
        let in_folder = |id: usize, folder: PathBuf| Tab {
            id,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                stamps: Default::default(),
                layout: PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Terminal,
                    cwd: folder,
                    path: None,
                    session: None,
                    served: None,
                    title: None,
                }),
                pinned: false,
                focused: 0,
            }),
        };
        let root = std::env::temp_dir();
        let worktree = root.join("shop.worktrees").join("feature");
        let mut a = space_with("A", &[]);
        a.tabs = vec![
            in_folder(1, root.join("shop")),
            in_folder(2, worktree.join("src")),
        ];
        let mut b = space_with("B", &[]);
        b.tabs = vec![
            in_folder(3, worktree.clone()),
            in_folder(4, root.join("shop.worktrees").join("feature-2")),
        ];
        with_workspace(cx, vec![a, b], 0, move |ws, window, cx| {
            assert_eq!(ws.tab_titles_in_folder(&worktree, cx).len(), 2);
            ws.open_tab(PaneKind::Terminal, worktree.clone(), None, None, window, cx);
            assert_eq!(ws.tab_titles_in_folder(&worktree, cx).len(), 3);
            let built = ws.focused_pane().unwrap();
            let deleted = Rc::new(std::cell::Cell::new(false));
            let then = {
                let deleted = deleted.clone();
                move |_: &mut Window, _: &mut gpui_kit::App| deleted.set(true)
            };
            ws.close_tabs_in_folder_then(&worktree, then, window, cx);
            assert!(deleted.get());
            assert_eq!(ids(&ws.spaces[0].tabs), [1]);
            assert_eq!(ids(&ws.spaces[1].tabs), [4]);
            assert!(!ws.panes.contains_key(&built));
            assert!(ws.tab_titles_in_folder(&worktree, cx).is_empty());
        });
    }

    #[gpui::test]
    fn sidebar_width_survives_compact_toggle_and_respects_limits(cx: &mut TestAppContext) {
        with_workspace(cx, vec![space_with("A", &[])], 0, |ws, _, cx| {
            let width = |ws: &Workspace| {
                ws.sidebar_geometry(super::Side::Tabs, 1600., std::time::Instant::now())
                    .0
            };
            // Compact is an explicit state change: it never moves the tabs
            // between the strip and the sidebar.
            ws.set_tab_layout(TabLayout::Vertical, cx);
            ws.resize_tab_sidebar(345., cx);
            assert_eq!(width(ws), 345.);
            ws.set_sidebar_compact(true, cx);
            assert_eq!(width(ws), super::super::right_sidebar::ACTIVITY_BAR_WIDTH);
            // Resizing while compact leaves the saved expanded width alone.
            ws.resize_tab_sidebar(420., cx);
            assert_eq!(ws.tabs_sidebar_width, 345.);
            ws.set_sidebar_compact(false, cx);
            assert_eq!(width(ws), 345.);
            ws.resize_tab_sidebar(10., cx);
            assert_eq!(width(ws), 200.);
            ws.resize_tab_sidebar(900., cx);
            assert_eq!(width(ws), 480.);
        });
    }

    #[gpui::test]
    fn dragging_below_the_minimum_clamps_instead_of_collapsing(cx: &mut TestAppContext) {
        with_workspace(cx, vec![space_with("A", &[])], 0, |ws, _, cx| {
            ws.set_tab_layout(TabLayout::Vertical, cx);
            ws.sidebar_compact = false;
            ws.resize_tab_sidebar(50., cx);
            // Dragging never collapses or reorients: it clamps at the minimum.
            assert_eq!(ws.tab_layout, TabLayout::Vertical);
            assert!(!ws.sidebar_compact);
            assert_eq!(
                ws.tabs_sidebar_width,
                gentle_core::workspaces::SIDEBAR_MIN_WIDTH
            );
        });
    }

    #[gpui::test]
    fn orientation_round_trip_preserves_width_and_active_tab(cx: &mut TestAppContext) {
        with_workspace(cx, vec![space_with("A", &[1, 2, 3])], 0, |ws, _, cx| {
            ws.set_tab_layout(TabLayout::Vertical, cx);
            ws.resize_tab_sidebar(345., cx);
            ws.space_mut().unwrap().active = 2;
            assert!(ws.tabs_sidebar_visible());

            ws.set_tab_layout(TabLayout::Horizontal, cx);
            assert!(!ws.tabs_sidebar_visible());
            assert!(ws.layout_profiles.current().horizontal_tabs());
            assert_eq!(ws.space().unwrap().active, 2);

            ws.set_tab_layout(TabLayout::Vertical, cx);
            assert!(ws.tabs_sidebar_visible());
            assert!(ws.layout_profiles.current().vertical_tabs());
            assert_eq!(ws.space().unwrap().active, 2);
            assert_eq!(ws.tabs_sidebar_width, 345.);
            assert!(!ws.tabs_sidebar_hidden);
        });
    }

    #[gpui::test]
    fn settings_syncs_live_panel_state_from_the_workspace(cx: &mut TestAppContext) {
        let captured = Rc::new(RefCell::new(None));
        let out = captured.clone();
        let window = Rc::new(RefCell::new(None));
        let window_out = window.clone();
        with_workspace(cx, vec![space_with("A", &[1])], 0, move |ws, window, cx| {
            *window_out.borrow_mut() = Some(window.window_handle());
            ws.set_tab_layout(TabLayout::Vertical, cx);
            ws.sidebar_compact = true;
            ws.tabs_sidebar_hidden = false;
            ws.sidebar_visible = true;
            crate::shared::themes::init(cx);
            ws.open_settings(window, cx);
            let Some((Overlay::Settings(view), _)) = &ws.overlay else {
                panic!("Configuration must open from the workspace");
            };
            *out.borrow_mut() = Some((cx.entity(), view.clone()));
        });
        let (workspace, view) = captured.borrow_mut().take().unwrap();
        let window = window.borrow_mut().take().unwrap();
        let initial = cx.update(|cx| {
            (
                view.read(cx).files_sidebar(),
                view.read(cx).sidebar_compact(),
                view.read(cx).tabs_sidebar_hidden(),
            )
        });
        assert!(initial.0);
        assert!(initial.1);
        assert!(!initial.2);

        // The title bar toggles Files while the screen is open; the screen's
        // cached flags must follow the workspace.
        cx.update_window(window, |_, window, cx| {
            workspace.update(cx, |ws, cx| ws.toggle_sidebar(window, cx))
        })
        .unwrap();
        let after = cx.update(|cx| {
            (
                view.read(cx).files_sidebar(),
                view.read(cx).sidebar_compact(),
                view.read(cx).tabs_sidebar_hidden(),
            )
        });
        assert!(!after.0);
        assert!(after.1);
        assert!(!after.2);
    }

    #[gpui::test]
    fn compact_toggle_never_hides_vertical_tabs(cx: &mut TestAppContext) {
        with_workspace(cx, vec![space_with("A", &[1])], 0, |ws, _, cx| {
            ws.set_tab_layout(TabLayout::Vertical, cx);
            ws.toggle_sidebar_compact(cx);
            assert!(ws.sidebar_compact);
            assert!(ws.tabs_sidebar_visible());
            ws.toggle_sidebar_compact(cx);
            assert!(!ws.sidebar_compact);
            assert!(ws.tabs_sidebar_visible());

            ws.set_tab_layout(TabLayout::Horizontal, cx);
            ws.toggle_sidebar_compact(cx);
            assert!(ws.layout_profiles.current().horizontal_tabs());
            assert!(!ws.tabs_sidebar_visible());
            assert!(!ws.sidebar_compact);
        });
    }

    /// Choosing a placement from the title bar's primary menu must keep the
    /// shown workspace and its active tab untouched.
    #[gpui::test]
    fn primary_menu_placement_keeps_the_workspace_selection(cx: &mut TestAppContext) {
        with_workspace(
            cx,
            vec![space_with("A", &[1, 2]), space_with("B", &[3])],
            1,
            |ws, _, cx| {
                ws.tab_layout = TabLayout::Horizontal;
                ws.space_mut().unwrap().active = 1;
                let focused = ws.focused_pane();
                assert_eq!(ws.current, 1);
                assert_eq!(ws.space().unwrap().active, 1);

                ws.set_tab_layout(TabLayout::Vertical, cx);

                assert_eq!(ws.tab_layout, TabLayout::Vertical);
                assert_eq!(ws.current, 1, "placement keeps the shown workspace");
                assert_eq!(
                    ws.space().unwrap().active,
                    1,
                    "placement keeps the active tab"
                );
                assert_eq!(
                    ws.focused_pane(),
                    focused,
                    "placement keeps the focused pane"
                );
            },
        );
    }

    fn sorted(ids: Vec<usize>) -> Vec<usize> {
        let mut ids = ids;
        ids.sort_unstable();
        ids
    }

    /// Deleting a workspace below the shown one, then dragging a workspace,
    /// leaves the selection and the shown workspace pointing at the same
    /// workspaces (it used to index out of range).
    #[gpui::test]
    fn deleting_then_moving_workspaces_keeps_the_selection_consistent(cx: &mut TestAppContext) {
        let spaces = vec![
            space_with("A", &[1, 2]),
            space_with("B", &[3, 4]),
            space_with("C", &[5, 6, 7]),
        ];
        with_workspace(cx, spaces, 2, |ws, window, cx| {
            ws.tab_selection = Some(selection(2, 5, &[5, 6]));
            ws.delete_workspace(0, window, cx);
            assert_eq!(ws.current, 1);
            assert_eq!(ws.space().unwrap().name, "C");
            let sel = ws.tab_selection.as_ref().expect("selection kept");
            assert_eq!(sel.space, 1);
            assert_eq!(sorted(ws.selected_tab_ids(1)), [5, 6]);

            ws.move_workspace(0, 1, window, cx);
            assert_eq!(ws.spaces[0].name, "C");
            assert_eq!(ws.current, 0);
            assert_eq!(ws.tab_selection.as_ref().unwrap().space, 0);
            assert_eq!(sorted(ws.selected_tab_ids(0)), [5, 6]);
        });
    }

    /// An ordinary click keeps the clicked tab as the anchor, so a later
    /// Shift-click selects the range from it.
    #[gpui::test]
    fn shift_click_after_an_ordinary_click_selects_the_range(cx: &mut TestAppContext) {
        with_workspace(
            cx,
            vec![space_with("A", &[1, 2, 3, 4])],
            0,
            |ws, window, cx| {
                ws.apply_tab_click(1, false, false, None, window, cx);
                assert_eq!(ws.space().unwrap().active, 1);
                assert!(ws.selected_tab_ids(0).is_empty());
                ws.apply_tab_click(3, false, true, None, window, cx);
                assert_eq!(sorted(ws.selected_tab_ids(0)), [2, 3, 4]);
                // The range follows only the tabs shown by a filter.
                ws.apply_tab_click(0, false, false, None, window, cx);
                ws.apply_tab_click(3, false, true, Some(&[1, 4]), window, cx);
                assert_eq!(sorted(ws.selected_tab_ids(0)), [1, 4]);
            },
        );
    }

    /// A batch close is remembered so reopening restores the lowest index
    /// first.
    #[gpui::test]
    fn a_multi_close_reopens_the_lowest_index_first(cx: &mut TestAppContext) {
        with_workspace(
            cx,
            vec![space_with("A", &[1, 2, 3, 4])],
            0,
            |ws, _window, cx| {
                ws.remember_closes(0, &[(0, false), (2, false)], cx);
                let indices: Vec<usize> = ws.closed.iter().map(|c| c.index).collect();
                // The last one pushed is the first one reopened.
                assert_eq!(indices, [2, 0]);
            },
        );
    }

    /// While pane mode is on, moving, splitting and closing keep the keyboard
    /// on the pane-mode handle, so a pane's own keys (Enter, Tab, Backspace)
    /// can't act; leaving the mode gives it back to the focused pane.
    #[gpui::test]
    fn pane_mode_keeps_the_keyboard_after_moving_splitting_and_closing(cx: &mut TestAppContext) {
        use super::super::{ClosePane, ExitPaneMode, FocusPaneLeft, SplitRight, TogglePaneMode};
        use crate::shared::pane::SplitAxis;

        with_workspace(cx, vec![space_with("A", &[])], 0, |ws, window, cx| {
            ws.open_workspace_tab(0, PaneKind::Terminal, window, cx);
            let terminal = Some((PaneKind::Terminal, std::env::temp_dir()));
            ws.split(SplitAxis::Horizontal, terminal.clone(), false, window, cx);
            let right = ws.focused_pane().unwrap();

            ws.on_toggle_pane_mode(&TogglePaneMode, window, cx);
            assert!(ws.pane_mode_focus.is_focused(window));

            let held = |ws: &Workspace, window: &Window, step: &str| {
                assert!(ws.pane_mode, "{step}: pane mode ended");
                assert!(
                    ws.pane_mode_focus.is_focused(window),
                    "{step}: a pane took the keyboard"
                );
            };
            ws.on_focus_pane_left(&FocusPaneLeft, window, cx);
            assert_ne!(ws.focused_pane(), Some(right), "focus moved left");
            held(ws, window, "move");
            ws.on_split_right(&SplitRight, window, cx);
            held(ws, window, "split");
            ws.on_close_pane(&ClosePane, window, cx);
            held(ws, window, "close");

            ws.on_exit_pane_mode(&ExitPaneMode, window, cx);
            assert!(!ws.pane_mode);
            let pane = ws.focused_pane().unwrap();
            assert!(ws.panes[&pane].item.focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn pane_mode_ends_when_focus_leaves_it(cx: &mut TestAppContext) {
        use super::super::TogglePaneMode;
        use crate::shared::pane::SplitAxis;

        with_workspace(cx, vec![space_with("A", &[])], 0, |ws, window, cx| {
            ws.open_workspace_tab(0, PaneKind::Terminal, window, cx);
            let terminal = Some((PaneKind::Terminal, std::env::temp_dir()));
            ws.split(SplitAxis::Horizontal, terminal, false, window, cx);
            let right = ws.focused_pane().unwrap();
            let left = ws
                .tab()
                .unwrap()
                .leaves()
                .into_iter()
                .find(|id| *id != right)
                .unwrap();

            // Nothing moved: the mode holds.
            ws.on_toggle_pane_mode(&TogglePaneMode, window, cx);
            ws.sync_pane_mode(false, window, cx);
            assert!(
                ws.pane_mode,
                "the mode holds while its handle has the keyboard"
            );

            // A click inside the other pane focuses it: the mode ends and
            // the clicked pane keeps the keyboard.
            ws.panes[&left].item.focus.focus(window, cx);
            ws.sync_pane_mode(false, window, cx);
            assert!(!ws.pane_mode, "click: the mode ended");
            assert!(
                ws.panes[&left].item.focus.is_focused(window),
                "click: the pane keeps it"
            );

            // Tab moves focus outside the panes (the tab bar's + button).
            ws.on_toggle_pane_mode(&TogglePaneMode, window, cx);
            let elsewhere = cx.focus_handle();
            elsewhere.focus(window, cx);
            ws.sync_pane_mode(false, window, cx);
            assert!(!ws.pane_mode, "Tab: the mode ended");
            assert!(
                elsewhere.is_focused(window),
                "Tab: the focused control keeps it"
            );

            // Covering the panes (or the window going to the background)
            // still ends it and hands the keyboard back.
            ws.on_toggle_pane_mode(&TogglePaneMode, window, cx);
            ws.sync_pane_mode(true, window, cx);
            assert!(!ws.pane_mode, "covered: the mode ended");
            let pane = ws.focused_pane().unwrap();
            assert!(
                ws.panes[&pane].item.focus.is_focused(window),
                "covered: back to the pane"
            );
        });
    }
}
