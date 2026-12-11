//! The tab sidebar from the keyboard: "Browse tabs" highlights the shown
//! tab, the arrows move the highlight through the tabs on screen without
//! opening them, Enter opens one and Esc gives focus back. Nothing here
//! changes a saved preference (tab placement, rail, folded workspaces).

use std::cell::{Cell, RefCell};

use super::*;
use crate::features::palette::TabRow;

actions!(
    tab_list,
    [
        SelectNext,
        SelectPrev,
        SelectFirst,
        SelectLast,
        Open,
        Cancel
    ]
);

/// Arrows, Enter and Esc always work; j/k/gg/G only with the Vim keys on.
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("GentleTabList && !Input");
    let vim = Some("GentleTabList && vim && !Input");
    cx.bind_keys([
        KeyBinding::new("up", SelectPrev, ctx),
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("enter", Open, ctx),
        KeyBinding::new("escape", Cancel, ctx),
        KeyBinding::new("k", SelectPrev, vim),
        KeyBinding::new("j", SelectNext, vim),
        KeyBinding::new("g g", SelectFirst, vim),
        KeyBinding::new("shift-g", SelectLast, vim),
    ]);
}

pub(in super::super) struct TabList {
    focus: FocusHandle,
    /// The list's scroll, which its scrollbar in the sidebar tracks too.
    pub(super) scroll: ScrollHandle,
    /// While browsing: the highlighted tab's id, and where focus was.
    browsing: Option<(Option<usize>, Option<FocusHandle>)>,
    /// The highlight moved: scroll it into view when it is next laid out.
    reveal: Rc<Cell<bool>>,
    /// Each workspace's own tab list, which scrolls inside the Accordion
    /// once it is taller than its share.
    groups: RefCell<HashMap<usize, ScrollHandle>>,
    /// The horizontal tab strip's scroll.
    pub(in super::super) strip: ScrollHandle,
    /// The compact rail's scroll.
    pub(super) rail: ScrollHandle,
    /// Whether the last drawn navigator was the compact rail.
    pub(super) rail_shown: Cell<bool>,
    /// Where each tab row was last drawn, by tab id.
    rows: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Rows to keep in place while tabs change place, at most one per
    /// scrolling list ([`Workspace::anchor_tab_rows`]).
    anchor: Rc<RefCell<Vec<Anchor>>>,
    /// A tab was opened from the keyboard: scroll the horizontal strip to it.
    reveal_strip: Rc<Cell<bool>>,
}

/// The lists that draw tab rows and can keep one in place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum TabListKind {
    /// The horizontal strip in the title bar.
    Strip,
    /// The expanded navigator's rows.
    Accordion,
    /// The compact rail's tiles.
    Rail,
}

/// The first row in view of a scrolled list, and where it was, before
/// another tab moved: the list scrolls back under it once it is drawn.
struct Anchor {
    id: usize,
    /// Which list measured it: only a row of that list moves it back.
    kind: TabListKind,
    /// The workspace whose own Accordion list it is; `None` for a list
    /// shared by every workspace.
    group: Option<usize>,
    /// A frame was drawn since it was set: one more without its row and
    /// it is dropped, so it never scrolls a list it didn't measure.
    seen: bool,
    list: ScrollHandle,
    horizontal: bool,
    at: Pixels,
}

impl TabList {
    pub(in super::super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            browsing: None,
            reveal: Default::default(),
            groups: Default::default(),
            strip: ScrollHandle::new(),
            rail: ScrollHandle::new(),
            rail_shown: Cell::new(false),
            rows: Default::default(),
            anchor: Default::default(),
            reveal_strip: Default::default(),
        }
    }

    /// Workspace `space`'s own tab list scroll.
    pub(super) fn group_scroll(&self, space: usize) -> ScrollHandle {
        self.groups.borrow_mut().entry(space).or_default().clone()
    }

    pub(super) fn browsing(&self) -> bool {
        self.browsing.is_some()
    }

    fn highlighted(&self) -> Option<usize> {
        self.browsing.as_ref().and_then(|(tab, _)| *tab)
    }
}

impl Workspace {
    /// The tab sidebar takes the keyboard. With horizontal tabs, the rail or
    /// no room for the panel there is no list to browse: the palette lists
    /// the tabs instead.
    pub(in super::super) fn on_browse_tabs(
        &mut self,
        _: &BrowseTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scale = f32::from(window.rem_size()) / 16.;
        let width = f32::from(window.viewport_size().width) / scale;
        let layout = self
            .responsive_plan(width, scale, std::time::Instant::now(), cx)
            .layout;
        // Whatever covers the window ends browsing on the next render
        // (`sync_tab_list`), so the palette lists the tabs then too.
        let agents_session = self.overlay.is_none() && self.agents_overlay_session(cx).is_some();
        let listed = !self.covered(agents_session, window, cx)
            && self.tab_layout == TabLayout::Vertical
            && self.navigation_visible()
            && !layout.compact
            && layout.tabs.0 > 0.;
        if !listed {
            self.open_palette(Category::Tabs, window, cx);
            return;
        }
        if self.tab_list.browsing() {
            return;
        }
        let back = window.focused(cx);
        self.tab_list.browsing = Some((None, back));
        let tabs = self.listed_tabs(cx);
        let start = tabs.iter().find(|tab| tab.shown).or(tabs.first());
        self.highlight_tab(start.map(|tab| tab.id), cx);
        self.tab_list.focus.focus(window, cx);
    }

    /// The tabs on screen, in the order the Accordion draws them.
    fn listed_tabs(&self, cx: &App) -> Vec<TabEntry> {
        let searching = self.searching(cx);
        (0..self.spaces.len())
            .filter(|space| searching || self.sidebar_space_listed(*space))
            .flat_map(|space| self.accordion_tabs(space, cx))
            .collect()
    }

    /// Whether a workspace's tabs are drawn: it is open, or it is the shown
    /// one, folded, while its tabs are browsed.
    pub(super) fn sidebar_space_listed(&self, index: usize) -> bool {
        self.sidebar_space_open(index) || (self.tab_list.browsing() && index == self.current)
    }

    fn highlight_tab(&mut self, id: Option<usize>, cx: &mut Context<Self>) {
        if let Some((tab, _)) = &mut self.tab_list.browsing {
            *tab = id;
            self.tab_list.reveal.set(true);
            cx.notify();
        }
    }

    /// Every listed tab can be highlighted, so `step` gets the highlighted
    /// position and the last one, and clamps at the ends.
    fn move_highlight(
        &mut self,
        step: impl Fn(Option<usize>, usize) -> usize,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.listed_tabs(cx);
        let at = self.tab_list.highlighted();
        let at = tabs.iter().position(|tab| Some(tab.id) == at);
        let next = tabs
            .len()
            .checked_sub(1)
            .map(|last| tabs[step(at, last)].id);
        self.highlight_tab(next, cx);
    }

    fn open_highlighted(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.tab_list.highlighted();
        let Some(tab) = self
            .listed_tabs(cx)
            .into_iter()
            .find(|tab| Some(tab.id) == at)
        else {
            return;
        };
        self.tab_list.browsing = None;
        self.go_to_tab(tab.id, window, cx);
    }

    /// Show a tab of any workspace. Nothing happens when it closed meanwhile.
    pub(in super::super) fn go_to_tab(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.spaces.iter().enumerate().find_map(|(space, s)| {
            let index = s.tabs.iter().position(|tab| tab.id == id)?;
            Some((space, index))
        });
        let Some((space, index)) = found else {
            return;
        };
        if space == self.current {
            self.activate(index, window, cx);
        } else {
            // Its active tab first, so only that one is built.
            self.spaces[space].active = index;
            self.switch_workspace(space, window, cx);
        }
    }

    /// Every workspace's tabs, for the palette, then this machine's
    /// sessions no tab holds, under the workspace the sidebar lists them in.
    pub(in super::super) fn palette_tabs(&self, cx: &App) -> Vec<TabRow> {
        let tabs = (0..self.spaces.len())
            .flat_map(|space| self.sidebar_tabs(space, cx))
            .map(|tab| TabRow {
                id: tab.id,
                title: tab.title.to_string(),
                workspace: self.spaces[tab.space].name.clone(),
                icon: tab.kind.icon(),
                current: tab.shown,
                detached: None,
            });
        let detached = self.detached_sessions(cx).into_iter().map(|d| TabRow {
            id: 0,
            title: d.at.title.clone(),
            workspace: match d.placement {
                gentle_core::remote_machines::Placement::Workspace(index) => {
                    self.spaces[index].name.clone()
                }
                _ => language::text(cx, "workspace.sidebar.other_folders"),
            },
            icon: IconName::Unlink,
            current: false,
            detached: Some(d.at),
        });
        tabs.chain(detached).collect()
    }

    fn cancel_browsing(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, back)) = self.tab_list.browsing.take() {
            match back {
                Some(back) => back.focus(window, cx),
                None => self.focus_active(window, cx),
            }
            cx.notify();
        }
    }

    /// Browsing lasts while the list is drawn and holds the keyboard (the
    /// leader borrows it). Called on every render.
    pub(in super::super) fn sync_tab_list(
        &mut self,
        drawn: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tab_list.browsing() || (drawn && self.leader.is_some()) {
            return;
        }
        if !self.tab_list.focus.is_focused(window) {
            self.tab_list.browsing = None;
        } else if !drawn {
            self.cancel_browsing(&Cancel, window, cx);
        }
    }

    /// The list's keyboard, only while browsing: a click on it at any other
    /// time must not take focus from the pane.
    pub(super) fn tab_list_keys(
        &self,
        list: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let list = list.track_scroll(&self.tab_list.scroll);
        if !self.tab_list.browsing() {
            return list;
        }
        list.track_focus(&self.tab_list.focus)
            .key_context(if crate::shared::vim_keys::enabled(cx) {
                "GentleTabList vim"
            } else {
                "GentleTabList"
            })
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                this.move_highlight(|at, last| at.map_or(0, |ix| (ix + 1).min(last)), cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                this.move_highlight(|at, last| at.map_or(last, |ix| ix.saturating_sub(1)), cx)
            }))
            .on_action(
                cx.listener(|this, _: &SelectFirst, _, cx| this.move_highlight(|_, _| 0, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectLast, _, cx| this.move_highlight(|_, last| last, cx)),
            )
            .on_action(cx.listener(Self::open_highlighted))
            .on_action(cx.listener(Self::cancel_browsing))
    }

    pub(super) fn is_tab_highlighted(&self, id: usize) -> bool {
        self.tab_list.highlighted() == Some(id)
    }

    /// An invisible layer over the highlighted row that scrolls the list just
    /// enough to show it, once per move (the wheel stays free after that).
    /// Measures a tab row (or horizontal tab) where it is drawn and, when it
    /// is the anchor, scrolls its list so it stays where it was.
    pub(in super::super) fn track_tab_row(&self, id: usize, kind: TabListKind) -> impl IntoElement {
        let (rows, anchor) = (self.tab_list.rows.clone(), self.tab_list.anchor.clone());
        canvas(
            move |bounds, window, _| {
                rows.borrow_mut().insert(id, bounds);
                let mut anchors = anchor.borrow_mut();
                let Some(at) = anchors.iter().position(|k| k.id == id && k.kind == kind) else {
                    return;
                };
                let kept = anchors.remove(at);
                let by = if kept.horizontal {
                    kept.at - bounds.origin.x
                } else {
                    kept.at - bounds.origin.y
                };
                if by == px(0.) {
                    return;
                }
                let mut offset = kept.list.offset();
                if kept.horizontal {
                    offset.x += by;
                } else {
                    offset.y += by;
                }
                kept.list.set_offset(offset);
                window.on_next_frame(|window, _| window.refresh());
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Called at the start of every frame: an anchor whose row wasn't drawn
    /// in the frame after it was set is dropped.
    pub(in super::super) fn expire_tab_anchor(&self) {
        let mut anchors = self.tab_list.anchor.borrow_mut();
        anchors.retain(|kept| !kept.seen);
        anchors.iter_mut().for_each(|kept| kept.seen = true);
    }

    /// The next frame scrolls the horizontal strip to the shown tab.
    pub(in super::super) fn reveal_shown_tab(&self) {
        self.tab_list.reveal_strip.set(true);
    }

    /// An invisible layer over the shown horizontal tab that scrolls the
    /// strip to it after a keyboard move.
    pub(in super::super) fn reveal_strip_tab(&self) -> impl IntoElement {
        let (strip, reveal) = (
            self.tab_list.strip.clone(),
            self.tab_list.reveal_strip.clone(),
        );
        canvas(
            move |tab, window, _| {
                let view = strip.bounds();
                if !reveal.take() || view.size.width <= px(0.) {
                    return;
                }
                let by = if tab.left() < view.left() {
                    view.left() - tab.left()
                } else if tab.right() > view.right() {
                    view.right() - tab.right()
                } else {
                    return;
                };
                let mut offset = strip.offset();
                offset.x += by;
                strip.set_offset(offset);
                window.on_next_frame(|window, _| window.refresh());
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Tab `moved` of workspace `space` is about to change place: when the
    /// list showing it is scrolled, remember its first other row in view so
    /// the rows being read don't jump. At the start of the list nothing is
    /// kept: the tab coming to the front is meant to be seen.
    pub(in super::super) fn anchor_tab_rows(&self, space: usize, moved: usize, cx: &App) {
        let (list, kind, group) = match self.tab_layout {
            TabLayout::Horizontal if space == self.current => {
                (self.tab_list.strip.clone(), TabListKind::Strip, None)
            }
            // A folded workspace draws no rows to keep.
            TabLayout::Vertical if !self.sidebar_space_listed(space) => return,
            // The rail as drawn, also when the window compacted it.
            TabLayout::Vertical if self.tab_list.rail_shown.get() => {
                (self.tab_list.rail.clone(), TabListKind::Rail, None)
            }
            // A long workspace scrolls on its own unless a search lists all.
            TabLayout::Vertical if self.spaces.len() > 1 && !self.searching(cx) => (
                self.tab_list.group_scroll(space),
                TabListKind::Accordion,
                Some(space),
            ),
            TabLayout::Vertical => (self.tab_list.scroll.clone(), TabListKind::Accordion, None),
            _ => return,
        };
        let horizontal = kind == TabListKind::Strip;
        let offset = list.offset();
        if (if horizontal { offset.x } else { offset.y }) == px(0.) {
            return;
        }
        let start = |b: &Bounds<Pixels>| if horizontal { b.origin.x } else { b.origin.y };
        let view = list.bounds();
        let rows = self.tab_list.rows.borrow();
        let first = self.spaces[space]
            .tabs
            .iter()
            .filter(|tab| tab.id != moved)
            .filter_map(|tab| Some((tab.id, *rows.get(&tab.id)?)))
            .filter(|(_, row)| row.intersects(&view))
            .min_by(|a, b| {
                start(&a.1)
                    .partial_cmp(&start(&b.1))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        let mut anchors = self.tab_list.anchor.borrow_mut();
        anchors.retain(|kept| (kept.kind, kept.group) != (kind, group));
        anchors.extend(first.map(|(id, row)| Anchor {
            id,
            seen: false,
            kind,
            group,
            list,
            horizontal,
            at: start(&row),
        }));
    }

    /// The row of workspace `space` first scrolls into its own tab list, then
    /// the whole list scrolls to that.
    pub(super) fn reveal_highlight(&self, space: usize) -> impl IntoElement {
        let (scroll, reveal) = (self.tab_list.scroll.clone(), self.tab_list.reveal.clone());
        let group = self.tab_list.group_scroll(space);
        canvas(
            move |mut row, window, _| {
                if !reveal.take() {
                    return;
                }
                let mut moved = false;
                for list in [&group, &scroll] {
                    let Some(by) = reveal_by(row, list.bounds()) else {
                        continue;
                    };
                    let mut offset = list.offset();
                    offset.y += by;
                    list.set_offset(offset);
                    row.origin.y += by;
                    moved = true;
                }
                if moved {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// How far a list showing `list` must scroll to show all of `row`; `None`
/// when it already does.
pub(super) fn reveal_by(row: Bounds<Pixels>, list: Bounds<Pixels>) -> Option<Pixels> {
    if row.top() < list.top() {
        Some(list.top() - row.top())
    } else if row.bottom() > list.bottom() {
        Some(list.bottom() - row.bottom())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::view::tests::workspace_window;
    use super::*;
    use crate::features::palette::PaletteView;
    // `super::*` brings gpui's `test` too.
    use core::prelude::v1::test;
    use gpui_kit::{TestAppContext, VisualTestContext};

    /// A pane that holds the keyboard, as the real ones do.
    struct Pane(FocusHandle);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().track_focus(&self.0)
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    /// Workspace A with tabs 11 and 12, B with 21 and 22 (none built until
    /// shown), vertical tabs, both groups open; tab 11 shown and focused.
    fn fixture(cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
        let (workspace, mut cx) = workspace_window(cx);
        cx.update(|window, cx| {
            cx.set_reduce_motion(true);
            crate::features::files::init(cx);
            bind_keys(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-alt-w", BrowseTabs, None),
                KeyBinding::new("escape", CloseOverlay, Some("GentleWorkspace")),
            ]);
            cx.set_global(PaneFactories {
                terminal: Some(Rc::new(|_, _, cx| {
                    let focus = cx.focus_handle();
                    PaneItem {
                        kind: PaneKind::Terminal,
                        view: cx.new(|_| Pane(focus.clone())).into(),
                        focus,
                        title: Rc::new(|_| "Terminal".into()),
                        unsaved: None,
                    }
                })),
                ..Default::default()
            });
            window.activate_window();
            workspace.update(cx, |ws, cx| {
                for (space, ids) in [(0, [11, 12]), (1, [21, 22])] {
                    ws.spaces[space].sidebar_expanded = true;
                    ws.spaces[space].tabs = ids.map(saved).into();
                }
                // Opened in reverse: the list shows them in the order above.
                for (opened, id) in [(4, 11), (3, 12), (2, 21), (1, 22)] {
                    ws.restore_tab_stamps(
                        id,
                        gentle_core::workspaces::TabStamps { opened, active: 0 },
                    );
                }
                ws.next_id = 100;
                ws.save_task = Some(Task::ready(()));
                ws.set_tab_layout(TabLayout::Vertical, cx);
                ws.activate(0, window, cx);
            });
        });
        draw(&mut cx);
        (workspace, cx)
    }

    fn saved(id: usize) -> Tab {
        Tab {
            id,
            pinned: false,
            state: TabState::Unbuilt(SavedTab {
                stamps: Default::default(),
                layout: crate::shared::pane::PaneTree::Leaf(SavedPane {
                    kind: PaneKind::Terminal,
                    cwd: std::env::temp_dir(),
                    path: None,
                    session: None,
                    title: None,
                    served: None,
                }),
                pinned: false,
                focused: 0,
            }),
        }
    }

    fn order(ws: &Entity<Workspace>, space: usize, cx: &mut VisualTestContext) -> Vec<usize> {
        ws.read_with(cx, |ws, cx| {
            ws.sidebar_tabs(space, cx).iter().map(|t| t.id).collect()
        })
    }

    /// Activity in a tab of another workspace moves only that tab to the
    /// front of its own workspace: the shown workspace and tab, the
    /// keyboard focus and the folds stay. Ordering by opening ignores it.
    #[::gpui::test]
    fn background_activity_moves_only_that_tab(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        assert_eq!(order(&ws, 0, cx), vec![11, 12]);
        assert_eq!(order(&ws, 1, cx), vec![21, 22]);
        let focus = cx.update(|window, cx| window.focused(cx));
        ws.update(cx, |ws, cx| ws.touch_tab(22, cx));
        draw(cx);
        assert_eq!(order(&ws, 1, cx), vec![22, 21]);
        assert_eq!(order(&ws, 0, cx), vec![11, 12]);
        assert_eq!(shown(&ws, cx), 11);
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.current, 0);
            assert!(ws.spaces[1].sidebar_expanded);
            // The saved list keeps its own order; only drawing follows.
            let ids: Vec<usize> = ws.spaces[1].tabs.iter().map(|t| t.id).collect();
            assert_eq!(ids, vec![21, 22]);
        });
        assert_eq!(cx.update(|window, cx| window.focused(cx)), focus);

        cx.update(|_, cx| {
            cx.set_global(super::super::super::tab_order::Choice(
                gentle_core::workspaces::TabOrder::Opened,
            ))
        });
        draw(cx);
        assert_eq!(order(&ws, 1, cx), vec![21, 22]);
    }

    /// Pinned tabs stay first, in their own order, whatever the activity.
    #[::gpui::test]
    fn pinned_tabs_stay_first(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, cx| {
            ws.spaces[0].tabs[1].pinned = true;
            ws.touch_tab(11, cx);
        });
        draw(cx);
        assert_eq!(order(&ws, 0, cx), vec![12, 11]);
    }

    /// The first row in view of workspace `space`'s own list, and where.
    fn first_in_view(
        ws: &Entity<Workspace>,
        space: usize,
        list: &ScrollHandle,
        cx: &mut VisualTestContext,
    ) -> (usize, Pixels) {
        ws.read_with(cx, |ws, _| {
            let view = list.bounds();
            let rows = ws.tab_list.rows.borrow();
            ws.spaces[space]
                .tabs
                .iter()
                .filter_map(|tab| Some((tab.id, *rows.get(&tab.id)?)))
                .filter(|(_, row)| row.intersects(&view))
                .map(|(id, row)| (id, row.origin.y))
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                .unwrap()
        })
    }

    /// A reply finishing in a tab further down a scrolled list doesn't move
    /// the rows being read, though that tab goes to the front.
    #[::gpui::test]
    fn activity_keeps_the_rows_in_view_in_place(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| {
            for id in 30..80 {
                ws.spaces[1].tabs.push(saved(id));
            }
        });
        draw(cx);
        let list = ws.read_with(cx, |ws, _| ws.tab_list.group_scroll(1));
        list.set_offset(point(px(0.), px(-200.)));
        draw(cx);
        let (id, before) = first_in_view(&ws, 1, &list, cx);
        // Tab 21 is far below, out of view.
        ws.update(cx, |ws, cx| ws.touch_tab(21, cx));
        draw(cx);
        draw(cx);
        assert_eq!(order(&ws, 1, cx)[0], 21);
        let (still, after) = first_in_view(&ws, 1, &list, cx);
        assert_eq!(still, id);
        assert!((after - before).abs() < px(0.5), "{before:?} -> {after:?}");
    }

    /// Go to tab 1 and Next follow the drawn order, not the saved one.
    #[::gpui::test]
    fn tab_keys_follow_the_drawn_order(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| ws.spaces[0].tabs.push(saved(13)));
        draw(cx);
        ws.update(cx, |ws, cx| ws.touch_tab(12, cx));
        draw(cx);
        // Drawn: 12 (latest activity), 13 (opened just now), 11.
        assert_eq!(order(&ws, 0, cx), vec![12, 13, 11]);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.on_activate_tab1(&ActivateTab1, window, cx))
        });
        draw(cx);
        assert_eq!(shown(&ws, cx), 12);
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.on_next_tab(&NextTab, window, cx)));
        draw(cx);
        assert_eq!(shown(&ws, cx), 13);
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.on_next_tab(&NextTab, window, cx)));
        draw(cx);
        assert_eq!(shown(&ws, cx), 11);
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.on_prev_tab(&PrevTab, window, cx)));
        draw(cx);
        assert_eq!(shown(&ws, cx), 13);
    }

    /// Activity in a folded workspace keeps no row: nothing can scroll its
    /// list later when it opens again somewhere else.
    #[::gpui::test]
    fn folded_group_activity_cannot_arm_a_scroll_anchor(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| {
            ws.spaces[1].tabs.extend((30..80).map(saved));
        });
        draw(cx);
        let list = ws.read_with(cx, |ws, _| ws.tab_list.group_scroll(1));
        list.set_offset(point(px(0.), px(-200.)));
        draw(cx);
        ws.update(cx, |ws, cx| ws.toggle_sidebar_space(1, cx));
        draw(cx);
        ws.update(cx, |ws, cx| ws.touch_tab(21, cx));
        ws.read_with(cx, |ws, _| {
            assert!(!ws.spaces[1].sidebar_expanded);
            assert!(ws.tab_list.anchor.borrow().is_empty());
        });
    }

    /// An anchor whose row is not drawn in the next frame is dropped.
    #[::gpui::test]
    fn an_undrawn_anchor_expires(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| {
            ws.tab_list.anchor.borrow_mut().push(Anchor {
                id: 999,
                kind: TabListKind::Accordion,
                group: None,
                seen: false,
                list: ScrollHandle::new(),
                horizontal: false,
                at: px(0.),
            });
        });
        draw(cx);
        ws.update(cx, |_, cx| cx.notify());
        draw(cx);
        ws.read_with(cx, |ws, _| assert!(ws.tab_list.anchor.borrow().is_empty()));
    }

    /// Go to tab 8 with fewer tabs shows the last drawn tab, as before.
    #[::gpui::test]
    fn missing_numbered_position_clamps_to_last_drawn_tab(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, cx| ws.touch_tab(12, cx));
        draw(cx);
        assert_eq!(order(&ws, 0, cx), vec![12, 11]);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.on_activate_tab8(&ActivateTab8, window, cx))
        });
        draw(cx);
        assert_eq!(shown(&ws, cx), 11);
    }

    /// An anchor is only taken back by a row of the list that measured it:
    /// the same tab drawn in another list (the rail after the window
    /// compacted) leaves it alone, and it then expires.
    #[::gpui::test]
    fn another_list_never_takes_the_anchor(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        let list = ScrollHandle::new();
        list.set_offset(point(px(0.), px(-40.)));
        ws.update(cx, |ws, _| {
            ws.tab_list.anchor.borrow_mut().push(Anchor {
                id: 11,
                kind: TabListKind::Rail,
                group: None,
                seen: false,
                list: list.clone(),
                horizontal: false,
                at: px(5000.),
            });
        });
        draw(cx);
        ws.update(cx, |_, cx| cx.notify());
        draw(cx);
        assert_eq!(list.offset().y, px(-40.));
        ws.read_with(cx, |ws, _| assert!(ws.tab_list.anchor.borrow().is_empty()));
    }

    /// The rail the window compacted to keeps the reader in place, though
    /// the saved preference is the expanded navigator.
    #[::gpui::test]
    fn an_automatically_compacted_rail_is_anchored(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| ws.spaces[1].tabs.extend((30..80).map(saved)));
        cx.simulate_resize(size(px(480.), px(800.)));
        draw(cx);
        ws.read_with(cx, |ws, _| {
            assert!(!ws.sidebar_compact);
            assert!(
                ws.tab_list.rail_shown.get(),
                "the window compacted the navigator"
            );
        });
        let rail = ws.read_with(cx, |ws, _| ws.tab_list.rail.clone());
        rail.set_offset(point(px(0.), px(-200.)));
        draw(cx);
        let before = rail.offset().y;
        assert!(before < px(0.));
        ws.update(cx, |ws, cx| ws.touch_tab(21, cx));
        draw(cx);
        draw(cx);
        assert_eq!(order(&ws, 1, cx)[0], 21);
        // A tile was inserted above the reader: the rail scrolled with it.
        assert!(
            rail.offset().y < before,
            "{before:?} -> {:?}",
            rail.offset().y
        );
    }

    /// Replies in two scrolled workspaces before the next frame keep the
    /// rows being read in place in both, as each list has its own anchor.
    #[::gpui::test]
    fn two_scrolled_groups_keep_their_rows(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| {
            ws.spaces[0].tabs.extend((130..180).map(saved));
            ws.spaces[1].tabs.extend((30..80).map(saved));
        });
        draw(cx);
        let lists = ws.read_with(cx, |ws, _| [0, 1].map(|s| ws.tab_list.group_scroll(s)));
        lists
            .iter()
            .for_each(|l| l.set_offset(point(px(0.), px(-200.))));
        draw(cx);
        let before = [0, 1].map(|s| first_in_view(&ws, s, &lists[s], cx));
        ws.update(cx, |ws, cx| {
            ws.touch_tab(11, cx);
            ws.touch_tab(21, cx);
        });
        draw(cx);
        draw(cx);
        let after = [0, 1].map(|s| first_in_view(&ws, s, &lists[s], cx));
        for s in 0..2 {
            assert_eq!(after[s].0, before[s].0);
            assert!(
                (after[s].1 - before[s].1).abs() < px(0.5),
                "{before:?} -> {after:?}"
            );
        }
    }

    /// While a search lists every match, the whole list scrolls, and that
    /// is the one that keeps the reader in place.
    #[::gpui::test]
    fn a_search_anchors_the_list_that_scrolls(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| ws.spaces[1].tabs.extend((30..80).map(saved)));
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.tab_search
                    .update(cx, |input, cx| input.set_value("terminal", window, cx))
            })
        });
        draw(cx);
        let list = ws.read_with(cx, |ws, _| ws.tab_list.scroll.clone());
        list.set_offset(point(px(0.), px(-400.)));
        draw(cx);
        let (id, before) = first_in_view(&ws, 1, &list, cx);
        ws.update(cx, |ws, cx| ws.touch_tab(21, cx));
        draw(cx);
        draw(cx);
        let (still, after) = first_in_view(&ws, 1, &list, cx);
        assert_eq!(still, id);
        assert!((after - before).abs() < px(0.5), "{before:?} -> {after:?}");
    }

    /// Stepping from the keyboard to a tab past the end of a narrow strip
    /// scrolls the strip to it.
    #[::gpui::test]
    fn keyboard_steps_reveal_the_tab_in_the_strip(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, cx| {
            ws.spaces[0].tabs.extend((130..180).map(saved));
            ws.set_tab_layout(TabLayout::Horizontal, cx);
        });
        cx.simulate_resize(size(px(700.), px(600.)));
        draw(cx);
        // From the first drawn tab, Previous wraps to the last one.
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.on_activate_tab1(&ActivateTab1, window, cx))
        });
        draw(cx);
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.on_prev_tab(&PrevTab, window, cx)));
        draw(cx);
        draw(cx);
        ws.read_with(cx, |ws, _| {
            let shown = ws.tab().unwrap().id;
            let tab = ws.tab_list.rows.borrow()[&shown];
            let view = ws.tab_list.strip.bounds();
            assert!(ws.tab_list.strip.offset().x < px(0.));
            assert!(tab.left() >= view.left() && tab.right() <= view.right() + px(0.5));
        });
    }

    fn press(cx: &mut VisualTestContext, keys: &str) {
        cx.simulate_keystrokes(keys);
        draw(cx);
    }

    fn shown(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
        ws.read_with(cx, |ws, _| ws.tab().unwrap().id)
    }

    fn highlighted(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<usize> {
        ws.read_with(cx, |ws, _| ws.tab_list.highlighted())
    }

    /// Arrows cross workspaces without opening or building a tab, Esc gives
    /// focus back, Enter opens only the highlighted tab.
    #[::gpui::test]
    fn arrows_highlight_escape_returns_and_enter_opens(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        let before = cx.update(|window, cx| window.focused(cx));
        press(cx, "ctrl-alt-w");
        assert_eq!(highlighted(&ws, cx), Some(11));
        press(cx, "up");
        assert_eq!(highlighted(&ws, cx), Some(11));
        press(cx, "down down");
        assert_eq!(highlighted(&ws, cx), Some(21));
        assert_eq!(shown(&ws, cx), 11);
        ws.read_with(cx, |ws, _| assert!(!ws.spaces[1].tabs[0].is_built()));
        press(cx, "escape");
        assert_eq!(highlighted(&ws, cx), None);
        assert_eq!(cx.update(|window, cx| window.focused(cx)), before);

        press(cx, "ctrl-alt-w down down enter");
        assert_eq!(shown(&ws, cx), 21);
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.current, 1);
            assert!(!ws.tab_list.browsing());
            assert!(!ws.spaces[1].tabs[1].is_built());
        });
        cx.update(|window, cx| assert!(!ws.read(cx).tab_list.focus.is_focused(window)));
        press(cx, "ctrl-alt-w down enter");
        assert_eq!(shown(&ws, cx), 22);
    }

    /// j and k move only with the Vim keys on.
    #[::gpui::test]
    fn vim_keys_are_opt_in(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        press(cx, "ctrl-alt-w j");
        assert_eq!(highlighted(&ws, cx), Some(11));
        cx.update(|_, cx| crate::shared::vim_keys::set_for_test(true, cx));
        ws.update(cx, |_, cx| cx.notify());
        draw(cx);
        press(cx, "j");
        assert_eq!(highlighted(&ws, cx), Some(12));
        press(cx, "shift-g");
        assert_eq!(highlighted(&ws, cx), Some(22));
        press(cx, "k");
        assert_eq!(highlighted(&ws, cx), Some(21));
        press(cx, "g g");
        assert_eq!(highlighted(&ws, cx), Some(11));
    }

    /// The shown workspace, folded, opens only while browsing; a folded one
    /// beside it is skipped.
    #[::gpui::test]
    fn folded_workspaces_keep_their_saved_state(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, _| {
            ws.spaces
                .iter_mut()
                .for_each(|s| s.sidebar_expanded = false)
        });
        press(cx, "ctrl-alt-w down down");
        assert_eq!(highlighted(&ws, cx), Some(12));
        ws.read_with(cx, |ws, _| {
            assert!(ws.sidebar_space_listed(0));
            assert!(!ws.sidebar_space_listed(1));
        });
        press(cx, "escape");
        ws.read_with(cx, |ws, _| {
            assert!(!ws.sidebar_space_listed(0));
            assert!(ws.spaces.iter().all(|s| !s.sidebar_expanded));
        });
    }

    /// With no list on screen the palette lists the tabs and the layout
    /// stays as the user left it.
    #[::gpui::test]
    fn without_the_list_the_palette_lists_the_tabs(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        let picker = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
            press(cx, "ctrl-alt-w");
            ws.read_with(cx, |ws, cx| {
                assert!(!ws.tab_list.browsing());
                let Some((Overlay::Palette(view), _)) = &ws.overlay else {
                    panic!("the palette opens");
                };
                let view: &PaletteView = view.read(cx);
                assert!(view.category() == Category::Tabs);
            });
            cx.update(|window, cx| ws.update(cx, |ws, cx| ws.close_overlay(window, cx)));
            draw(cx);
        };
        ws.update(cx, |ws, cx| ws.set_sidebar_compact(true, cx));
        draw(cx);
        picker(&ws, cx);
        ws.read_with(cx, |ws, _| assert!(ws.sidebar_compact));
        ws.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Horizontal, cx));
        draw(cx);
        picker(&ws, cx);
        ws.read_with(cx, |ws, _| assert!(ws.tab_layout == TabLayout::Horizontal));
    }

    /// Over a screen the list cannot take the keyboard (the next render
    /// would end browsing): the palette lists the tabs instead.
    #[::gpui::test]
    fn a_covered_window_lists_the_tabs_in_the_palette(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.open_palette(Category::Commands, window, cx))
        });
        draw(cx);
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.on_browse_tabs(&BrowseTabs, window, cx)));
        draw(cx);
        ws.read_with(cx, |ws, cx| {
            assert!(!ws.tab_list.browsing());
            let Some((Overlay::Palette(view), _)) = &ws.overlay else {
                panic!("the palette stays open");
            };
            let view: &PaletteView = view.read(cx);
            assert!(view.category() == Category::Tabs);
        });
    }

    /// The panel going away while browsing gives the keyboard back.
    #[::gpui::test]
    fn losing_the_list_gives_focus_back(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        let before = cx.update(|window, cx| window.focused(cx));
        press(cx, "ctrl-alt-w");
        assert!(ws.read_with(cx, |ws, _| ws.tab_list.browsing()));
        ws.update(cx, |ws, cx| ws.set_sidebar_compact(true, cx));
        draw(cx);
        assert!(!ws.read_with(cx, |ws, _| ws.tab_list.browsing()));
        assert_eq!(cx.update(|window, cx| window.focused(cx)), before);
    }

    /// A window too narrow for the panel compacts it without touching the
    /// saved choice; at every interface size that means the palette.
    #[::gpui::test]
    fn automatic_compaction_counts_as_no_list(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        for scale in [0.8, 1., 1.5] {
            // The window takes its rem from the theme on every render.
            cx.update(|_, cx| {
                gpui_kit::component::Theme::global_mut(cx).font_size = px(16. * scale)
            });
            for (width, listed) in [(1600., true), (480., false)] {
                cx.simulate_resize(size(px(width * scale), px(800.)));
                draw(cx);
                cx.update(|window, _| assert_eq!(window.rem_size(), px(16. * scale)));
                press(cx, "ctrl-alt-w");
                ws.read_with(cx, |ws, _| {
                    assert_eq!(ws.tab_list.browsing(), listed, "{width} at {scale}");
                    assert_eq!(ws.overlay.is_some(), !listed, "{width} at {scale}");
                    assert!(!ws.sidebar_compact);
                });
                if listed {
                    press(cx, "escape");
                } else {
                    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.close_overlay(window, cx)));
                    draw(cx);
                }
            }
        }
    }

    /// The leader borrows focus before it runs `w`; Esc still goes back to
    /// the pane, not to the guide.
    #[::gpui::test]
    fn the_leader_key_browses_and_escape_returns_to_the_pane(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        cx.update(|_, cx| {
            cx.bind_keys([KeyBinding::new("ctrl-space w", BrowseTabs, None)]);
            let selection = ws.update(cx, |_, cx| {
                super::super::super::leader::watch_leader_keys(cx.weak_entity(), cx)
            });
            selection.detach();
        });
        let before = cx.update(|window, cx| window.focused(cx));
        press(cx, "ctrl-space");
        assert!(ws.read_with(cx, |ws, _| ws.leader.is_some()));
        press(cx, "w");
        press(cx, "down");
        assert_eq!(highlighted(&ws, cx), Some(12));
        press(cx, "escape");
        assert_eq!(cx.update(|window, cx| window.focused(cx)), before);
    }

    /// Enter in the picker shows that tab, building only it, across
    /// workspaces and within one; Esc leaves everything as it was.
    #[::gpui::test]
    fn the_picker_shows_the_chosen_tab(cx: &mut TestAppContext) {
        let (ws, mut cx) = fixture(cx);
        let cx = &mut cx;
        ws.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Horizontal, cx));
        draw(cx);
        let before = cx.update(|window, cx| window.focused(cx));
        press(cx, "ctrl-alt-w down down");
        press(cx, "escape");
        assert_eq!(shown(&ws, cx), 11);
        assert!(ws.read_with(cx, |ws, _| ws.overlay.is_none()));
        assert_eq!(cx.update(|window, cx| window.focused(cx)), before);

        press(cx, "ctrl-alt-w");
        press(cx, "down down down enter");
        assert_eq!(shown(&ws, cx), 22);
        ws.read_with(cx, |ws, _| {
            assert!(ws.overlay.is_none());
            assert!(ws.tab_layout == TabLayout::Horizontal);
            assert!(!ws.spaces[1].tabs[0].is_built());
        });
        press(cx, "ctrl-alt-w");
        press(cx, "down down enter");
        assert_eq!(shown(&ws, cx), 21);
        // Reordered while the picker is open: the id still names the tab.
        press(cx, "ctrl-alt-w");
        ws.update(cx, |ws, _| ws.spaces[0].tabs.swap(0, 1));
        press(cx, "enter");
        assert_eq!(shown(&ws, cx), 11);
        // Closed while it is open: nothing moves.
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.go_to_tab(999, window, cx)));
        assert_eq!(shown(&ws, cx), 11);
    }
}
