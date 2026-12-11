//! Accordion: every workspace is a group that opens in place, several at
//! once, with its tabs on an indent guide; the shown tab carries the accent
//! marker. A tab of another workspace opens it. While searching, every
//! workspace with a match opens. After its tabs come this machine's
//! sessions no tab holds whose folder is in it, detached; those in no
//! workspace's folder list after the workspaces.

use super::machines::Detached;
use super::parts::INDENT;
use gentle_core::remote_machines::Placement;

/// Tallest one workspace's tab list grows in the Accordion (at 100%)
/// while other workspaces are listed: about a dozen rows.
const GROUP_MAX_HEIGHT: f32 = 360.;
use super::*;
use crate::shared::language;
use gpui_kit::component::scroll::ScrollableElement as _;

impl Workspace {
    pub(in super::super) fn render_accordion_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let searching = self.searching(cx);
        let mut list = v_flex()
            .id("accordion-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .gap_px();
        list = self
            .tab_list_keys(list, cx)
            .child(self.workspace_section(cx));
        let query = self.tab_search.read(cx).value().trim().to_lowercase();
        let detached = self.detached_sessions(cx);
        let mut matches = 0;
        for mut space in self.sidebar_spaces(cx) {
            space.tabs = self.accordion_tab_count(space.index, cx);
            let tabs = self.accordion_tabs(space.index, cx);
            let named = space.name.to_lowercase().contains(&query);
            let sessions: Vec<&Detached> = detached
                .iter()
                .filter(|d| d.placement == Placement::Workspace(space.index))
                .filter(|d| !searching || named || d.at.title.to_lowercase().contains(&query))
                .collect();
            if searching && tabs.is_empty() && sessions.is_empty() && !named {
                continue;
            }
            matches += 1;
            let open = searching || self.sidebar_space_listed(space.index);
            list = list.child(self.space_row(&space, Some(open), "accordion-space", cx));
            if !open {
                continue;
            }
            // The indent guide: a tree's, under the workspace's chevron.
            // With other workspaces listed, a long one scrolls on its own so
            // the headings after it stay in reach.
            let bounded = !searching && self.spaces.len() > 1;
            let mut guide = v_flex()
                .id(("accordion-tabs", space.index))
                .track_scroll(&self.tab_list.group_scroll(space.index))
                .when(bounded, |guide| {
                    guide
                        .max_h(rems(GROUP_MAX_HEIGHT / 16.))
                        .overflow_y_scroll()
                })
                .flex_none()
                .ml(rems(10. / 16.))
                .pl(rems(4. / 16.))
                .border_l_1()
                .border_color(ui::border().opacity(0.6))
                .gap_px();
            if tabs.is_empty() && sessions.is_empty() {
                guide = guide.child(Self::quiet_row(
                    language::text(cx, "workspace.sidebar.no_sessions"),
                    INDENT - 14.,
                ));
            }
            for tab in &tabs {
                guide = guide.child(self.tab_row(tab, INDENT - 14., cx));
                if tab.panes > 1 {
                    guide = guide.children(self.split_sidebar_rows(tab, cx));
                }
            }
            for session in sessions {
                guide = guide.child(self.detached_row(session, cx));
            }
            list = list.child(guide);
        }
        let elsewhere = self.other_folders_group(&detached, cx);
        let machines = self.machines_section(cx);
        let bots = self.bots_sidebar(gentle_core::remote_machines::THIS_MACHINE, &query, cx);
        if searching && matches == 0 && elsewhere.is_none() && machines.is_none() && bots.is_none()
        {
            list = list.child(Self::quiet_row(
                language::text(cx, "workspace.sidebar.no_match"),
                0.,
            ));
        }
        list = list.children(elsewhere).children(bots).children(machines);
        v_flex()
            .size_full()
            .pt_2()
            .child(self.sidebar_search(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .vertical_scrollbar(&self.tab_list.scroll),
            )
            .child(self.new_tab_tiles(("sidebar-add-agent", "sidebar-add-terminal"), cx))
            .into_any_element()
    }

    /// How many tabs workspace `index` lists here, counted once: those
    /// following another machine's session and relay terminals list under
    /// Machines instead.
    pub(super) fn accordion_tab_count(&self, index: usize, cx: &App) -> usize {
        self.spaces[index]
            .tabs
            .iter()
            .filter(|tab| {
                self.tab_machine(&tab.state, cx).is_none()
                    && !self.tab_lists_under_machine(&tab.state, cx)
            })
            .count()
    }
}
