//! Pure rules for named workspaces: picking a name nobody else uses,
//! multi-selecting tabs, reordering workspaces, stepping to the next or
//! previous workspace or agent tab, what closing a workspace's last tab
//! does, the folders remembered as recent and which workspaces the title
//! bar's chip lists.

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::Value;

/// `base`, or `base 2`, `base 3`… when taken.
pub fn unique_name<'a>(taken: impl IntoIterator<Item = &'a str> + Clone, base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "workspace" } else { base };
    let free = |name: &str| {
        !taken
            .clone()
            .into_iter()
            .any(|t| t.eq_ignore_ascii_case(name))
    };
    if free(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| free(name))
        .expect("an unused name")
}

/// Result of applying a tab click to a multi-selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionUpdate {
    /// Selected tab ids, in no particular order.
    pub selected: Vec<usize>,
    /// The anchor id for the next range selection.
    pub anchor: Option<usize>,
    /// Whether the click should also activate the clicked tab.
    pub activate: bool,
}

/// Apply a tab click to the current selection.
///
/// `tabs` are the tab ids in display order; `selected` are the currently
/// selected ids; `anchor` is the last ordinary or toggle click; `clicked`
/// is the tab that was clicked. `platform_modifier` is Cmd on macOS or
/// Ctrl elsewhere; `shift` is Shift.
///
/// Ordinary click clears the selection and activates the tab. The platform
/// modifier toggles the clicked tab. Shift selects the range from the
/// anchor to the clicked tab. Shift takes precedence over the platform
/// modifier when both are held.
pub fn select_tab(
    tabs: &[usize],
    selected: &[usize],
    anchor: Option<usize>,
    clicked: usize,
    platform_modifier: bool,
    shift: bool,
) -> SelectionUpdate {
    if shift {
        // An anchor that is not among the tabs shown (filtered out, closed)
        // falls back to the clicked tab.
        let anchor = anchor.filter(|a| tabs.contains(a)).unwrap_or(clicked);
        let range = range_between(tabs, anchor, clicked);
        SelectionUpdate {
            selected: range,
            anchor: Some(anchor),
            activate: false,
        }
    } else if platform_modifier {
        let mut new_selected: Vec<usize> = selected.to_vec();
        if new_selected.contains(&clicked) {
            new_selected.retain(|&id| id != clicked);
        } else {
            new_selected.push(clicked);
        }
        SelectionUpdate {
            selected: new_selected,
            anchor: Some(clicked),
            activate: false,
        }
    } else {
        SelectionUpdate {
            selected: Vec::new(),
            anchor: Some(clicked),
            activate: true,
        }
    }
}

fn range_between(tabs: &[usize], from: usize, to: usize) -> Vec<usize> {
    let Some(from_idx) = tabs.iter().position(|&id| id == from) else {
        return Vec::new();
    };
    let Some(to_idx) = tabs.iter().position(|&id| id == to) else {
        return Vec::new();
    };
    let (start, end) = if from_idx <= to_idx {
        (from_idx, to_idx)
    } else {
        (to_idx, from_idx)
    };
    tabs[start..=end].to_vec()
}

/// Decide the new pinned state for a multi-selection.
///
/// If any selected tab is unpinned, every selected tab is pinned; otherwise
/// every selected tab is unpinned. Returns `None` when the selection is empty.
pub fn pin_state_for_selection(
    is_pinned: impl Fn(usize) -> bool,
    selected: &[usize],
) -> Option<bool> {
    if selected.is_empty() {
        return None;
    }
    Some(selected.iter().any(|&id| !is_pinned(id)))
}

/// Where a new tab asked to go at `to` lands among `len` tabs whose first
/// `pinned_count` are pinned: pinned tabs stay ahead of the rest, so it is
/// kept inside its own group, at the nearest end when `to` is outside it.
pub fn slot_in_pin_group(to: usize, pinned: bool, pinned_count: usize, len: usize) -> usize {
    if pinned {
        to.min(pinned_count)
    } else {
        to.clamp(pinned_count, len)
    }
}

/// The active tab index after closing tabs at `removed` indices.
///
/// `len` is the original number of tabs; `active` is the original active
/// index. `removed` must contain distinct indices in any order.
pub fn active_after_removals(len: usize, active: usize, removed: &[usize]) -> usize {
    let removed_set: HashSet<usize> = removed.iter().copied().collect();
    let removed_before = removed_set.iter().filter(|&&idx| idx < active).count();
    let remaining = len.saturating_sub(removed_set.len());
    active
        .saturating_sub(removed_before)
        .min(remaining.saturating_sub(1))
}

/// What a left click on a tab does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabClick {
    /// Show the tab (and keep it as the range anchor).
    Activate,
    /// Start renaming the tab (plain double-click).
    Rename,
    /// Toggle or range-select; never activates.
    Select,
    /// Nothing: the second click of a modified double-click.
    Ignore,
}

/// Decide a tab click from its count and modifiers. Modifiers win over the
/// click count, so a Cmd/Ctrl/Shift double-click never starts a rename.
pub fn tab_click_action(click_count: usize, platform_modifier: bool, shift: bool) -> TabClick {
    match (platform_modifier || shift, click_count) {
        (true, 0 | 1) => TabClick::Select,
        (true, _) => TabClick::Ignore,
        (false, 0 | 1) => TabClick::Activate,
        (false, _) => TabClick::Rename,
    }
}

/// Return the indices of tabs removed in one batch from highest to lowest:
/// removing in this order keeps every remaining index valid, and pushing
/// closes onto the reopen stack in this order makes the lowest index pop
/// (reopen) first.
pub fn close_stack_order(indices: &[usize]) -> Vec<usize> {
    let mut sorted = indices.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    sorted
}

/// Adjust a workspace index after another workspace is deleted.
/// Returns `None` when the indexed state referred to the deleted workspace.
pub fn adjust_workspace_index_after_delete(index: usize, deleted: usize) -> Option<usize> {
    if index == deleted {
        None
    } else if index > deleted {
        Some(index - 1)
    } else {
        Some(index)
    }
}

/// Reorder workspaces by moving the workspace at `from` to `to`.
///
/// Returns a vector where position `new_index` holds the old index that now
/// sits there.
pub fn reorder_workspaces(count: usize, from: usize, to: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    if from != to && from < count && to < count {
        let item = order.remove(from);
        order.insert(to, item);
    }
    order
}

/// One step from `current` (forward or back, wrapping around) to the nearest
/// other item `marked` holds as `true`: every workspace in sidebar order, or
/// a workspace's agent tabs. `None` when no other item is marked (zero or one
/// workspace, no agent tab besides the shown one).
pub fn step(marked: &[bool], current: usize, forward: bool) -> Option<usize> {
    let len = marked.len();
    if len == 0 {
        return None;
    }
    let current = current.min(len - 1);
    (1..len)
        .map(|k| {
            if forward {
                (current + k) % len
            } else {
                (current + len - k) % len
            }
        })
        .find(|&index| marked[index])
}

/// Map old workspace indices to their new indices from a reordering.
///
/// `order[new_index] == old_index`. The returned vector satisfies
/// `remap[old_index] == new_index`.
pub fn workspace_index_remap(order: &[usize]) -> Vec<usize> {
    let mut remap = vec![0; order.len()];
    for (new_idx, old_idx) in order.iter().enumerate() {
        remap[*old_idx] = new_idx;
    }
    remap
}

/// What closing a workspace's last tab does while other workspaces are
/// open (with only one, it always stays). The user's choice in
/// Configuration, saved in the app's `settings.json` ([`Self::SETTINGS_KEY`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LastTabClose {
    /// Ask each time, with a way to remember the answer.
    #[default]
    Ask,
    /// Close the workspace too and show the previous one.
    CloseWorkspace,
    /// Keep the empty workspace open.
    KeepOpen,
}

impl LastTabClose {
    /// Key of the app's `settings.json`.
    pub const SETTINGS_KEY: &'static str = "lastTabClose";
    pub const ALL: [Self; 3] = [Self::Ask, Self::CloseWorkspace, Self::KeepOpen];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::CloseWorkspace => "close",
            Self::KeepOpen => "keep",
        }
    }

    /// The saved value; anything unreadable asks, so a typo never closes a
    /// workspace on its own.
    pub fn from_json(value: &Value) -> Self {
        value
            .as_str()
            .and_then(|id| Self::ALL.into_iter().find(|choice| choice.id() == id))
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::from(self.id())
    }
}

/// How the tabs inside each workspace are ordered: pinned tabs first, in
/// the order they were pinned, then the rest newest first. The user's
/// choice in Configuration, saved in the app's `settings.json`
/// ([`Self::SETTINGS_KEY`]). Workspaces themselves are never reordered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabOrder {
    /// The last message sent or reply finished first.
    #[default]
    Activity,
    /// The most recently opened first; going back to a tab doesn't move it.
    Opened,
}

impl TabOrder {
    /// Key of the app's `settings.json`.
    pub const SETTINGS_KEY: &'static str = "tabOrder";
    pub const ALL: [Self; 2] = [Self::Activity, Self::Opened];

    /// What the settings file calls it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Opened => "opened",
        }
    }

    /// The saved value; anything unreadable is the default.
    pub fn from_json(value: &Value) -> Self {
        value
            .as_str()
            .and_then(|id| Self::ALL.into_iter().find(|order| order.id() == id))
            .unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        Value::from(self.id())
    }
}

/// When a tab was opened and when it last had activity (a message sent or
/// a reply finished), as increasing stamps. Zero: unknown (a tab saved
/// before they existed), which keeps its saved place among equals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TabStamps {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub opened: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl TabStamps {
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }

    /// What `order` sorts by: a tab opened after its last activity counts
    /// as active since it opened.
    pub fn key(self, order: TabOrder) -> u64 {
        match order {
            TabOrder::Activity => self.active.max(self.opened),
            TabOrder::Opened => self.opened,
        }
    }
}

/// The next stamp: the current time in milliseconds, but always after
/// `last`, so two events in the same millisecond (or a clock that went
/// back) still order.
pub fn next_stamp(last: u64, now_ms: u64) -> u64 {
    now_ms.max(last + 1)
}

/// The order a workspace's tabs are shown in, as indices into `tabs`
/// (`(pinned, stamps)` in their saved order): pinned ones first in their
/// saved order, then the rest by `order`, newest first. Equal stamps keep
/// their saved order.
pub fn tab_display_order(tabs: &[(bool, TabStamps)], order: TabOrder) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..tabs.len()).collect();
    indices.sort_by(|&a, &b| {
        let ((pinned_a, stamps_a), (pinned_b, stamps_b)) = (tabs[a], tabs[b]);
        pinned_b
            .cmp(&pinned_a)
            .then_with(|| {
                if pinned_a {
                    std::cmp::Ordering::Equal
                } else {
                    stamps_b.key(order).cmp(&stamps_a.key(order))
                }
            })
            .then(a.cmp(&b))
    });
    indices
}

/// How many folders opened or closed as workspaces are remembered.
pub const RECENT_FOLDERS: usize = 10;

/// `recent` (most recent first) once `folder` was opened or closed as a
/// workspace: it goes first, once, and the oldest beyond
/// [`RECENT_FOLDERS`] go. Folders compare as given (the app passes
/// canonical roots).
pub fn remember_folder(recent: &mut Vec<PathBuf>, folder: PathBuf) {
    recent.retain(|known| *known != folder);
    recent.insert(0, folder);
    recent.truncate(RECENT_FOLDERS);
}

/// How many workspaces the title bar's workspace chip lists.
pub const CHIP_WORKSPACES: usize = 8;

/// The workspaces the chip lists, as indices in the window's order: the
/// `cap` used most recently (`last_active`, one per workspace), `current`
/// always among them. Ties go to the earlier workspace.
pub fn chip_workspaces(last_active: &[u64], current: usize, cap: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..last_active.len()).collect();
    order.sort_by_key(|&i| (i != current, std::cmp::Reverse(last_active[i]), i));
    order.truncate(cap);
    order.sort_unstable();
    order
}

/// A sidebar's width (px at 100 % interface size) before anyone drags it.
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 260.;
/// Narrower than this, a sidebar's header no longer fits.
pub const SIDEBAR_MIN_WIDTH: f32 = 200.;
pub const SIDEBAR_MAX_WIDTH: f32 = 480.;
/// The share of the window a sidebar may take at most.
pub const SIDEBAR_MAX_SHARE: f32 = 0.4;

/// A saved width as the app keeps it: between the minimum and the maximum,
/// the default when it isn't a number.
pub fn saved_sidebar_width(width: f32) -> f32 {
    if !width.is_finite() {
        return SIDEBAR_DEFAULT_WIDTH;
    }
    width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
}

/// The width a sidebar shows at in a `window` this wide: its saved width,
/// held to the window's share (and never below the minimum). The saved width
/// stays, so a wider window gives it back.
pub fn shown_sidebar_width(saved: f32, window: f32) -> f32 {
    let cap = (window * SIDEBAR_MAX_SHARE).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    saved_sidebar_width(saved).min(cap)
}

/// What dragging a sidebar's inner edge does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SidebarDrag {
    /// The sidebar takes this width.
    Width(f32),
}

/// Dragging a sidebar's edge to `pointer`, its distance from the sidebar's
/// outer edge, in a `window` this wide. Dragging only ever resizes: both
/// edges clamp, so nothing collapses, compacts, reopens or reorients by
/// itself.
pub fn drag_sidebar_width(pointer: f32, window: f32) -> f32 {
    if !pointer.is_finite() {
        return SIDEBAR_MIN_WIDTH;
    }
    pointer
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
        .min(shown_sidebar_width(pointer.max(SIDEBAR_MIN_WIDTH), window))
}

/// State owned by the active drag, not by the sidebar.
#[derive(Clone, Default)]
pub struct SidebarGesture {
    ended: bool,
}

impl SidebarGesture {
    pub fn update(
        &mut self,
        pointer: f32,
        window: f32,
        visible: bool,
        left_held: bool,
    ) -> Option<SidebarDrag> {
        // A later left press must not revive a stale drag payload.
        self.ended |= !left_held;
        if self.ended || !visible || !pointer.is_finite() {
            return None;
        }
        Some(SidebarDrag::Width(drag_sidebar_width(pointer, window)))
    }
}

/// A reversible ease-out-quint visibility transition, independent of layout width.
#[derive(Clone, Copy)]
pub struct SidebarSlide {
    from: f32,
    to: f32,
}

impl SidebarSlide {
    pub const SECONDS: f32 = 0.22;

    pub fn new(from: f32, opening: bool) -> Self {
        Self {
            from,
            to: if opening { 1. } else { 0. },
        }
    }

    pub fn fraction(self, elapsed: f32) -> f32 {
        let t = (elapsed / Self::SECONDS).clamp(0., 1.);
        if t == 0. {
            return self.from;
        }
        if t == 1. {
            return self.to;
        }
        self.to + (self.from - self.to) * (1. - t).powi(5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_tab_close_round_trips_and_unknown_values_ask() {
        for choice in LastTabClose::ALL {
            assert_eq!(LastTabClose::from_json(&choice.to_json()), choice);
        }
        for unknown in [
            Value::from("Close"),
            Value::from("always"),
            Value::from(true),
            Value::Null,
        ] {
            assert_eq!(LastTabClose::from_json(&unknown), LastTabClose::Ask);
        }
    }

    #[test]
    fn sidebar_slide_reverses_from_its_current_width_and_lands_exactly() {
        let closing = SidebarSlide::new(1., false);
        assert_eq!(closing.fraction(0.), 1.);
        let midway = closing.fraction(0.03);
        assert!(midway > 0. && midway < 1.);
        let opening = SidebarSlide::new(midway, true);
        assert_eq!(opening.fraction(0.), midway);
        assert!(opening.fraction(0.06) > midway);
        assert_eq!(opening.fraction(0.22), 1.);
        assert_eq!(closing.fraction(0.22), 0.);
    }

    #[test]
    fn a_drag_ends_with_the_left_button_and_stays_ended() {
        let mut drag = SidebarGesture::default();
        assert_eq!(
            drag.update(139., 1000., true, true),
            Some(SidebarDrag::Width(SIDEBAR_MIN_WIDTH))
        );
        assert_eq!(drag.update(240., 1000., true, false), None);
        assert_eq!(drag.update(240., 1000., true, true), None);
        assert_eq!(drag.update(240., 1000., false, true), None);
    }

    #[test]
    fn a_hidden_panel_never_reopens_from_a_drag() {
        assert_eq!(
            SidebarGesture::default().update(240., 1000., false, true),
            None
        );
        assert_eq!(
            SidebarGesture::default().update(400., 1000., false, true),
            None
        );
    }

    #[test]
    fn a_saved_sidebar_width_stays_between_the_minimum_and_the_maximum() {
        assert_eq!(saved_sidebar_width(320.), 320.);
        assert_eq!(saved_sidebar_width(120.), SIDEBAR_MIN_WIDTH);
        assert_eq!(saved_sidebar_width(900.), SIDEBAR_MAX_WIDTH);
        assert_eq!(saved_sidebar_width(f32::NAN), SIDEBAR_DEFAULT_WIDTH);
        assert_eq!(saved_sidebar_width(f32::INFINITY), SIDEBAR_DEFAULT_WIDTH);
    }

    #[test]
    fn a_sidebar_takes_at_most_40_percent_of_the_window() {
        // Wide window: the saved width shows as is.
        assert_eq!(shown_sidebar_width(400., 1600.), 400.);
        // 1000 px window: 40 % is 400.
        assert_eq!(shown_sidebar_width(480., 1000.), 400.);
        // Never narrower than the minimum, however small the window.
        assert_eq!(shown_sidebar_width(300., 300.), SIDEBAR_MIN_WIDTH);
        assert_eq!(shown_sidebar_width(f32::NAN, 1600.), SIDEBAR_DEFAULT_WIDTH);
    }

    #[test]
    fn dragging_only_resizes_and_clamps_at_both_edges() {
        // Between the edges the pointer's distance is the width.
        assert_eq!(drag_sidebar_width(330., 1600.), 330.);
        // The maximum edge, and the window share, stop the drag there.
        assert_eq!(drag_sidebar_width(700., 1600.), SIDEBAR_MAX_WIDTH);
        assert_eq!(drag_sidebar_width(450., 1000.), 400.);
        // The minimum edge holds at the minimum instead of collapsing.
        assert_eq!(
            drag_sidebar_width(SIDEBAR_MIN_WIDTH - 60., 1600.),
            SIDEBAR_MIN_WIDTH
        );
        assert_eq!(drag_sidebar_width(10., 1600.), SIDEBAR_MIN_WIDTH);
        assert_eq!(drag_sidebar_width(-20., 1600.), SIDEBAR_MIN_WIDTH);
    }

    #[test]
    fn names_stay_unique() {
        let taken = ["Default", "app", "app 2"];
        assert_eq!(unique_name(taken, "new"), "new");
        assert_eq!(unique_name(taken, "App"), "App 3");
        assert_eq!(unique_name(taken, "  "), "workspace");
    }

    #[test]
    fn ordinary_click_clears_selection_and_activates() {
        let update = select_tab(&[1, 2, 3], &[1, 3], Some(1), 2, false, false);
        assert_eq!(update.selected, Vec::<usize>::new());
        assert_eq!(update.anchor, Some(2));
        assert!(update.activate);
    }

    #[test]
    fn platform_modifier_toggles_a_tab() {
        let add = select_tab(&[1, 2, 3], &[1], Some(1), 3, true, false);
        assert_eq!(add.selected, vec![1, 3]);
        assert_eq!(add.anchor, Some(3));
        assert!(!add.activate);

        let remove = select_tab(&[1, 2, 3], &[1, 3], Some(3), 1, true, false);
        assert_eq!(remove.selected, vec![3]);
        assert_eq!(remove.anchor, Some(1));
    }

    #[test]
    fn shift_selects_range_from_anchor() {
        let forward = select_tab(&[10, 20, 30, 40], &[10], Some(10), 30, false, true);
        assert_eq!(forward.selected, vec![10, 20, 30]);
        assert_eq!(forward.anchor, Some(10));
        assert!(!forward.activate);

        let backward = select_tab(&[10, 20, 30, 40], &[40], Some(30), 10, false, true);
        assert_eq!(backward.selected, vec![10, 20, 30]);
        assert_eq!(backward.anchor, Some(30));
    }

    #[test]
    fn shift_without_anchor_selects_clicked_only() {
        let update = select_tab(&[1, 2, 3], &[], None, 2, false, true);
        assert_eq!(update.selected, vec![2]);
        assert_eq!(update.anchor, Some(2));
    }

    #[test]
    fn shift_takes_precedence_over_platform_modifier() {
        let update = select_tab(&[1, 2, 3, 4], &[1], Some(1), 3, true, true);
        assert_eq!(update.selected, vec![1, 2, 3]);
        assert!(!update.activate);
    }

    #[test]
    fn pin_state_pins_when_any_unpinned() {
        assert_eq!(pin_state_for_selection(|_| true, &[1, 2]), Some(false));
        assert_eq!(pin_state_for_selection(|id| id == 1, &[1, 2]), Some(true));
        assert_eq!(pin_state_for_selection(|_| false, &[1]), Some(true));
        assert_eq!(pin_state_for_selection(|_| true, &[]), None);
    }

    #[test]
    fn a_new_tab_lands_inside_its_pin_group() {
        // Two pinned tabs ahead of three others.
        assert_eq!(slot_in_pin_group(1, true, 2, 5), 1);
        assert_eq!(slot_in_pin_group(4, true, 2, 5), 2);
        assert_eq!(slot_in_pin_group(0, false, 2, 5), 2);
        assert_eq!(slot_in_pin_group(3, false, 2, 5), 3);
        assert_eq!(slot_in_pin_group(9, false, 2, 5), 5);
        // No pins: any slot up to the end.
        assert_eq!(slot_in_pin_group(0, false, 0, 3), 0);
    }

    #[test]
    fn active_after_removals_keeps_or_clamps_active() {
        // Active after removed tabs: unchanged.
        assert_eq!(active_after_removals(5, 3, &[0, 1]), 1);
        // Active before removed tabs: unchanged.
        assert_eq!(active_after_removals(5, 0, &[2, 3]), 0);
        // Active removed: selects the previous surviving tab.
        assert_eq!(active_after_removals(4, 3, &[2, 3]), 1);
        // Last tab removed: clamps.
        assert_eq!(active_after_removals(2, 1, &[1]), 0);
    }

    #[test]
    fn close_stack_order_is_descending() {
        assert_eq!(close_stack_order(&[1, 5, 2]), vec![5, 2, 1]);
        assert_eq!(close_stack_order(&[0]), vec![0]);
    }

    #[test]
    fn modifiers_win_over_click_count() {
        use TabClick::*;
        assert_eq!(tab_click_action(1, false, false), Activate);
        assert_eq!(tab_click_action(2, false, false), Rename);
        assert_eq!(tab_click_action(1, true, false), Select);
        assert_eq!(tab_click_action(1, false, true), Select);
        assert_eq!(tab_click_action(2, true, false), Ignore);
        assert_eq!(tab_click_action(2, false, true), Ignore);
        assert_eq!(tab_click_action(3, true, true), Ignore);
    }

    #[test]
    fn shift_with_a_hidden_anchor_falls_back_to_the_clicked_tab() {
        // The anchor (99) is not among the tabs shown (filtered by search).
        let update = select_tab(&[1, 2, 3], &[], Some(99), 2, false, true);
        assert_eq!(update.selected, vec![2]);
        assert_eq!(update.anchor, Some(2));
    }

    #[test]
    fn shift_after_an_ordinary_click_selects_from_that_tab() {
        let tabs = [1, 2, 3, 4];
        let click = select_tab(&tabs, &[], None, 2, false, false);
        assert!(click.activate);
        let range = select_tab(&tabs, &click.selected, click.anchor, 4, false, true);
        assert_eq!(range.selected, vec![2, 3, 4]);
    }

    #[test]
    fn adjust_workspace_index_after_delete_shifts_or_drops() {
        assert_eq!(adjust_workspace_index_after_delete(0, 0), None);
        assert_eq!(adjust_workspace_index_after_delete(1, 0), Some(0));
        assert_eq!(adjust_workspace_index_after_delete(2, 1), Some(1));
        assert_eq!(adjust_workspace_index_after_delete(0, 2), Some(0));
    }

    #[test]
    fn reorder_workspaces_moves_and_keeps_others() {
        assert_eq!(reorder_workspaces(5, 0, 3), vec![1, 2, 3, 0, 4]);
        assert_eq!(reorder_workspaces(5, 3, 0), vec![3, 0, 1, 2, 4]);
        assert_eq!(reorder_workspaces(3, 1, 1), vec![0, 1, 2]);
        assert_eq!(reorder_workspaces(3, 5, 0), vec![0, 1, 2]);
    }

    #[test]
    fn a_remembered_folder_goes_first_once_and_the_oldest_beyond_ten_go() {
        use std::path::PathBuf;
        let folder = |n: usize| PathBuf::from(format!("/f{n}"));
        let mut recent = Vec::new();
        remember_folder(&mut recent, folder(1));
        remember_folder(&mut recent, folder(2));
        assert_eq!(recent, [folder(2), folder(1)]);
        // Again: it moves to the front, never twice in the list.
        remember_folder(&mut recent, folder(1));
        assert_eq!(recent, [folder(1), folder(2)]);
        for n in 3..=12 {
            remember_folder(&mut recent, folder(n));
        }
        assert_eq!(RECENT_FOLDERS, 10);
        assert_eq!(recent, (3..=12).rev().map(folder).collect::<Vec<_>>());
    }

    #[test]
    fn the_chip_lists_every_workspace_while_they_fit() {
        assert_eq!(chip_workspaces(&[5, 1, 9], 1, 8), [0, 1, 2]);
        assert_eq!(chip_workspaces(&[], 0, 8), Vec::<usize>::new());
    }

    #[test]
    fn the_chip_lists_the_most_recently_used_in_the_windows_order() {
        // Ten workspaces: 0 and 1 the least recently used.
        let last_active = [1, 2, 30, 40, 50, 60, 70, 80, 90, 100];
        assert_eq!(CHIP_WORKSPACES, 8);
        assert_eq!(
            chip_workspaces(&last_active, 9, CHIP_WORKSPACES),
            [2, 3, 4, 5, 6, 7, 8, 9]
        );
        // The current one is always there, in its place, even when stale;
        // the least recent of the others gives way.
        assert_eq!(
            chip_workspaces(&last_active, 0, CHIP_WORKSPACES),
            [0, 3, 4, 5, 6, 7, 8, 9]
        );
        // Ties keep the window's order.
        assert_eq!(chip_workspaces(&[7, 7, 7], 2, 2), [0, 2]);
    }

    #[test]
    fn workspace_index_remap_inverts_order() {
        let order = vec![1, 2, 3, 0, 4];
        let remap = workspace_index_remap(&order);
        assert_eq!(remap, vec![3, 0, 1, 2, 4]);
        // Verify round-trip: order[new] should map back through remap.
        for (new, old) in order.iter().enumerate() {
            assert_eq!(remap[*old], new);
        }
    }

    /// Next / previous workspace: every one counts, in sidebar order, and the
    /// ends wrap around; with zero or one there is nowhere to go.
    #[test]
    fn stepping_through_workspaces_wraps_and_needs_two() {
        let three = [true; 3];
        assert_eq!(step(&three, 0, true), Some(1));
        assert_eq!(step(&three, 2, true), Some(0));
        assert_eq!(step(&three, 0, false), Some(2));
        assert_eq!(step(&three, 1, false), Some(0));
        assert_eq!(step(&[true], 0, true), None);
        assert_eq!(step(&[true], 0, false), None);
        assert_eq!(step(&[], 0, true), None);
        assert_eq!(step(&[], 0, false), None);
    }

    /// Next / previous agent: only the marked tabs count, the others are
    /// skipped, the ends wrap, and from an unmarked tab (a terminal) the
    /// nearest agent that way is next.
    #[test]
    fn stepping_through_agent_tabs_skips_the_others() {
        // agent, terminal, agent, canvas
        let agents = [true, false, true, false];
        assert_eq!(step(&agents, 0, true), Some(2));
        assert_eq!(step(&agents, 2, true), Some(0));
        assert_eq!(step(&agents, 0, false), Some(2));
        assert_eq!(step(&agents, 1, true), Some(2));
        assert_eq!(step(&agents, 1, false), Some(0));
        assert_eq!(step(&agents, 3, true), Some(0));
        assert_eq!(step(&agents, 3, false), Some(2));
        // The only agent is the shown tab: nothing to move to.
        assert_eq!(step(&[false, true, false], 1, true), None);
        assert_eq!(step(&[false, true, false], 1, false), None);
        // The only agent is another tab: both ways reach it.
        assert_eq!(step(&[false, true], 0, true), Some(1));
        assert_eq!(step(&[false, true], 0, false), Some(1));
        // No agent at all.
        assert_eq!(step(&[false, false], 0, true), None);
    }
}

#[cfg(test)]
mod tab_order_tests {
    use super::*;

    fn stamps(opened: u64, active: u64) -> TabStamps {
        TabStamps { opened, active }
    }

    /// Pinned tabs stay first in their own order; the rest go newest
    /// activity first, whatever their saved place.
    #[test]
    fn activity_puts_pins_first_then_latest_activity() {
        let tabs = [
            (true, stamps(1, 90)),
            (true, stamps(2, 0)),
            (false, stamps(3, 10)),
            (false, stamps(4, 50)),
            (false, stamps(5, 0)),
        ];
        assert_eq!(
            tab_display_order(&tabs, TabOrder::Activity),
            vec![0, 1, 3, 2, 4]
        );
    }

    /// Open A, then B, then go back to A only to read it: B stays first.
    /// Messages don't change the opening order either.
    #[test]
    fn opened_ignores_visits_and_messages() {
        let a = (false, stamps(1, 99));
        let b = (false, stamps(2, 0));
        assert_eq!(tab_display_order(&[a, b], TabOrder::Opened), vec![1, 0]);
        assert_eq!(tab_display_order(&[a, b], TabOrder::Activity), vec![0, 1]);
    }

    /// Tabs saved before stamps existed keep their saved order, after the
    /// ones with stamps.
    #[test]
    fn unstamped_tabs_keep_saved_order() {
        let tabs = [
            (false, TabStamps::default()),
            (false, TabStamps::default()),
            (false, stamps(7, 0)),
        ];
        for order in TabOrder::ALL {
            assert_eq!(tab_display_order(&tabs, order), vec![2, 0, 1]);
        }
    }

    #[test]
    fn stamps_always_increase() {
        assert_eq!(next_stamp(0, 500), 500);
        assert_eq!(next_stamp(500, 500), 501);
        assert_eq!(next_stamp(900, 100), 901);
    }

    #[test]
    fn order_round_trips_and_defaults_to_activity() {
        for order in TabOrder::ALL {
            assert_eq!(TabOrder::from_json(&order.to_json()), order);
        }
        assert_eq!(
            TabOrder::from_json(&Value::from("nope")),
            TabOrder::Activity
        );
        assert_eq!(TabOrder::from_json(&Value::Null), TabOrder::Activity);
    }

    #[test]
    fn unset_stamps_are_not_written() {
        assert_eq!(
            serde_json::to_value(TabStamps::default()).unwrap(),
            serde_json::json!({})
        );
        let back: TabStamps = serde_json::from_value(serde_json::json!({"opened": 3})).unwrap();
        assert_eq!(back, stamps(3, 0));
    }
}
