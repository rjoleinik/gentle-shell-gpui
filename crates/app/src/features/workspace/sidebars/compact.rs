//! Narrow workspace rail. It uses the same session and workspace model as
//! the expanded navigator, without changing the right-hand Files panel.
//!
//! One tile per workspace, on one axis. A click on a tile expands or
//! collapses that workspace, and any number of them can be expanded at
//! once: expanded shows its sessions under the tile, each with its own
//! working or attention state; collapsed carries their state on the tile,
//! counts them in a corner badge and names them on hover. The choice is the
//! navigator's own folding, saved with the workspace and open by default.
//! A session's row opens it; only the current workspace has the button to
//! add one.

use super::super::menu::WorkspaceMenuSource;
use super::*;
use crate::shared::language;

// Tiles are smaller than the rail and centered in it, so the column keeps
// a margin on each side and a badge on a tile's corner stays inside it.
const RAIL_INSET: f32 = 2.;
const TILE_WIDTH: f32 = 28.;
const TILE_HEIGHT: f32 = 28.;
const SESSION_HEIGHT: f32 = 24.;
const GROUP_GAP: f32 = 6.;

/// Compact tiles use the perimeter for both working and attention states.
/// Attention takes priority: a steady warning outline, without a dot.
fn compact_agent_status(running: bool, needs_you: bool, reduce_motion: bool) -> Option<Div> {
    if needs_you {
        Some(
            div()
                .absolute()
                .inset_0()
                .rounded(rems(6. / 16.))
                .border_1()
                .border_color(ui::warning()),
        )
    } else if running {
        Some(ui::tab_work_orbit(rems(6. / 16.), reduce_motion))
    } else {
        None
    }
}

impl Workspace {
    pub(super) fn render_compact_sidebar(
        &self,
        can_expand: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // No scrollbar: the 42 px rail leaves 7 px beside its 28 px tiles at
        // 100 %, less than the kit's thumb with its inset, which would cover them.
        let mut list = v_flex()
            .id("compact-workspaces")
            .track_scroll(&self.tab_list.rail)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .w_full()
            .items_center()
            .px(rems(RAIL_INSET / 16.))
            .gap_1();

        for space in self.sidebar_spaces(cx) {
            let index = space.index;
            let color = space.mark.hue();
            let tabs = self.sidebar_tabs(index, cx);
            let open = self.sidebar_space_open(index);
            // A collapsed workspace names its tabs on hover and carries
            // their state on its tile.
            let tip: SharedString = if open {
                space.tooltip(cx)
            } else {
                std::iter::once(space.tooltip(cx).to_string())
                    .chain(tabs.iter().map(|tab| format!("· {}", tab.tooltip(cx))))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .into()
            };
            let folded = (!open).then_some(&space.activity);
            let row = h_flex()
                .id(("compact-workspace", index))
                .relative()
                .when(index != 0, |d| d.mt(rems(GROUP_GAP / 16.)))
                .w(rems(TILE_WIDTH / 16.))
                .h(rems(TILE_HEIGHT / 16.))
                .flex_none()
                .justify_center()
                .rounded_md()
                .bg(color.opacity(0.12))
                .border_1()
                .border_color(if space.current {
                    color
                } else {
                    gpui_kit::transparent_black()
                })
                .hover(|d| d.bg(ui::surface_hover()))
                .cursor_pointer()
                .when(!self.popups_open(), |d| {
                    d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_sidebar_space(index, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_workspace_menu(
                            index,
                            WorkspaceMenuSource::Chip,
                            event.position,
                            window,
                            cx,
                        );
                    }),
                )
                .child(space.mark.glyph(11., 2, color))
                .children(folded.and_then(|activity| {
                    compact_agent_status(
                        activity.working > 0,
                        activity.needs_you > 0,
                        cx.reduce_motion(),
                    )
                }))
                .when_some(folded.filter(|_| space.tabs > 0), |d, activity| {
                    let tone = if activity.needs_you > 0 {
                        ui::warning()
                    } else if activity.working > 0 {
                        ui::accent()
                    } else {
                        ui::muted()
                    };
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(-4.))
                            .right(px(-4.))
                            .min_w(rems(12. / 16.))
                            .h(rems(12. / 16.))
                            .px(px(2.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(ui::popover_bg())
                            .border_1()
                            .border_color(tone.opacity(0.6))
                            .text_size(rems(8. / 16.))
                            .font_family(ui::mono())
                            .text_color(tone)
                            .child(space.tabs.to_string()),
                    )
                });
            list = list.child(row);
            if !open {
                continue;
            }
            let mut number = 0;
            for tab in tabs {
                if tab.panes > 1 {
                    let model = &self.spaces[index].tabs[tab.index];
                    let entries: Vec<_> = match &model.state {
                        TabState::Built { tree, .. } => tree
                            .leaves()
                            .into_iter()
                            .filter_map(|id| {
                                let pane = self.panes.get(&id)?;
                                Some((
                                    Some(id),
                                    pane.title.clone(),
                                    pane.item.kind,
                                    pane.running,
                                    pane.needs_you,
                                ))
                            })
                            .collect(),
                        TabState::Unbuilt(saved) => saved
                            .layout
                            .leaves()
                            .iter()
                            .map(|pane| (None, saved_title(pane, cx), pane.kind, false, false))
                            .collect(),
                    };
                    let tab_id = tab.id;
                    for (leaf, (pane, title, kind, running, needs_you)) in
                        entries.into_iter().enumerate()
                    {
                        number += 1;
                        let selected = tab.shown && pane.is_some() && pane == tab.pane;
                        let asleep = pane.is_some_and(|id| self.pane_asleep(id, cx));
                        let color = if needs_you {
                            ui::warning()
                        } else if running {
                            ui::accent()
                        } else if asleep {
                            ui::faint()
                        } else if selected {
                            ui::fg()
                        } else {
                            ui::muted()
                        };
                        let tip: SharedString =
                            format!("{} · {} · {}", space.name, number, title).into();
                        list = list.child(
                            h_flex()
                                .id(SharedString::from(format!("compact-pane-{tab_id}-{leaf}")))
                                .relative()
                                .when(leaf == 0, |d| {
                                    d.child(self.track_tab_row(tab_id, TabListKind::Rail))
                                })
                                .mt_px()
                                .w(rems(TILE_WIDTH / 16.))
                                .h(rems(SESSION_HEIGHT / 16.))
                                .flex_none()
                                .gap_px()
                                .justify_center()
                                .rounded_md()
                                .cursor_pointer()
                                .when(selected, |d| d.bg(ui::raised()))
                                .hover(|d| d.bg(ui::surface_hover()))
                                .when(!self.popups_open(), |d| {
                                    d.tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                })
                                .child(Icon::new(kind.icon()).xsmall().text_color(color))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(ui::mono())
                                        .text_color(color)
                                        .child(number.to_string()),
                                )
                                .children(compact_agent_status(
                                    running,
                                    needs_you,
                                    cx.reduce_motion(),
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(pane) = pane {
                                        this.reveal_pane(pane, window, cx);
                                    } else if let Some(tab_index) = this
                                        .spaces
                                        .get(index)
                                        .and_then(|s| s.tabs.iter().position(|t| t.id == tab_id))
                                    {
                                        if let TabState::Unbuilt(saved) =
                                            &mut this.spaces[index].tabs[tab_index].state
                                        {
                                            saved.focused = leaf;
                                        }
                                        this.spaces[index].active = tab_index;
                                        this.switch_workspace(index, window, cx);
                                    }
                                })),
                        );
                    }
                    continue;
                }

                number += 1;
                let tip: SharedString =
                    format!("{} · {} · {}", space.name, number, tab.tooltip(cx)).into();
                let row = h_flex()
                    .id(("compact-tab", tab.id))
                    .relative()
                    .child(self.track_tab_row(tab.id, TabListKind::Rail))
                    .mt_px()
                    .w(rems(TILE_WIDTH / 16.))
                    .h(rems(SESSION_HEIGHT / 16.))
                    .flex_none()
                    .gap_px()
                    .justify_center()
                    .rounded_md()
                    .when(tab.shown, |d| d.bg(ui::raised()))
                    .hover(|d| d.bg(ui::surface_hover()))
                    .when(!self.popups_open(), |d| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .child(Icon::new(tab.kind.icon()).xsmall().text_color(tab.tone()))
                    .child(
                        div()
                            .text_xs()
                            .font_family(ui::mono())
                            .text_color(tab.tone())
                            .child(number.to_string()),
                    )
                    .children(compact_agent_status(
                        tab.running,
                        tab.needs_you,
                        cx.reduce_motion(),
                    ))
                    .when_some(
                        tab.todo
                            .as_ref()
                            .filter(|_| crate::features::session::todo_style::tab_progress(cx)),
                        |d, brief| {
                            d.child(div().absolute().top(px(-2.)).right(px(-2.)).child(
                                crate::features::workspace::view::tab_todo_ring(
                                    ("compact-tab-todo", tab.id),
                                    brief,
                                    11.,
                                ),
                            ))
                        },
                    );
                list = list.child(self.tab_row_behavior(row, &tab, cx));
            }
            // An empty workspace keeps its button, or expanding it would
            // show nothing to open.
            if !space.current && space.tabs > 0 {
                continue;
            }
            list = list.child(
                h_flex()
                    .id(("compact-add-session", index))
                    .mt_px()
                    .w(rems(TILE_WIDTH / 16.))
                    .h(rems(SESSION_HEIGHT / 16.))
                    .flex_none()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(ui::surface_hover()))
                    .when(!self.popups_open(), |d| {
                        d.tooltip(|window, cx| {
                            Tooltip::new(language::text(
                                cx,
                                "workspace.sidebar.new_agent_or_terminal_short",
                            ))
                            .build(window, cx)
                        })
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_workspace_add_menu(index, event.position, window, cx);
                        }),
                    )
                    .child(Icon::new(IconName::Plus).small().text_color(ui::muted())),
            );
        }

        v_flex()
            .size_full()
            .items_center()
            .gap_1()
            .py_2()
            .when(can_expand, |d| {
                d.child(self.sidebar_compact_button(true, cx))
            })
            .child(list)
            .child(Self::new_workspace_button(
                "compact-new-workspace",
                IconName::FolderPlus,
                cx,
            ))
            .into_any_element()
    }
}
