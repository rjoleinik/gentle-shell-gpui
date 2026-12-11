//! `Render` for the workspace window.

use super::*;
use crate::shared::button::ActionButton;
use crate::shared::language;

/// The title bar's height; overlay screens open below it.
pub(super) const TITLE_BAR_HEIGHT: f32 = 36.;

/// Paint and clip the content inside the width allocated by the row; `edge`
/// is the panel border's color ([`crate::shared::panel_borders::edge`]).
fn sidebar_surface(side: Side, edge: Hsla, content: impl IntoElement) -> Div {
    div()
        .size_full()
        .min_w_0()
        .debug_selector(|| match side {
            Side::Tabs => "tabs-slide-surface".into(),
            Side::Files => "files-slide-surface".into(),
        })
        .rounded_xl()
        .bg(ui::panel())
        .border_1()
        .border_color(edge)
        .overflow_hidden()
        .child(content)
}

fn drag_saved_width(
    action: Option<gentle_core::workspaces::SidebarDrag>,
    pointer: f32,
    window: f32,
    saved: f32,
) -> Option<f32> {
    use gentle_core::workspaces::shown_sidebar_width;
    let Some(gentle_core::workspaces::SidebarDrag::Width(w)) = action else {
        return None;
    };
    // The window-share cap can render a sidebar narrower than its saved width.
    // A drag that still sits at or beyond that rendered edge is not asking to
    // shrink the saved width, so keep it; anything inside the edge resizes.
    let pinned_at_cap = saved > w && w == shown_sidebar_width(saved, window) && pointer >= w;
    (!pinned_at_cap).then_some(w)
}

impl Workspace {
    /// While this machine listens for other machines: a chip saying so,
    /// which opens Configuration on Remote access.
    fn render_host_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let address = crate::features::remote::listening(cx)?;
        let tip: SharedString = language::text(cx, "workspace.remote.host_tip")
            .replace("{}", &address.to_string())
            .into();
        Some(
            div()
                .id("remote-host-chip")
                .debug_selector(|| "remote-host-chip".into())
                .flex_none()
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| this.open_remote_access(window, cx)))
                .child(ui::chip(
                    language::text(cx, "workspace.remote.host_chip"),
                    ui::info(),
                ))
                .into_any_element(),
        )
    }

    /// Something over the window holds the keyboard and the pointer: a
    /// screen, the agents panel, a dialog or sheet, a drag or a browser
    /// popover. `agents_session` is whether the agents panel is open.
    pub(super) fn covered(&self, agents_session: bool, window: &mut Window, cx: &mut App) -> bool {
        self.floating_terminal_visible()
            || self.overlay.is_some()
            || agents_session
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
            || cx.has_active_drag()
            || crate::features::browser::popovers_open(cx)
    }

    fn sidebar_handle(&self, side: Side, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, revision) = match side {
            Side::Tabs => ("tabs-resize-handle", self.tabs_sidebar_motion.revision),
            Side::Files => ("files-resize-handle", self.files_sidebar_motion.revision),
        };
        let workspace = cx.entity().downgrade();
        ui::resize_handle(
            id,
            self.sidebar_drag_active(side, cx),
            !cx.has_active_drag(),
        )
        .absolute()
        .top_0()
        .bottom_0()
        .when(matches!(side, Side::Tabs), |d| d.right(rems(-6. / 16.)))
        // The Files wrapper includes the gap in its bounds, so the handle
        // can receive input there without overlapping the cached panel view.
        .when(matches!(side, Side::Files), |d| d.left_0().occlude())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_drag(
            SidebarDrag::new(side, cx.entity_id(), revision),
            move |drag, _, _, cx| {
                let _ = workspace.update(cx, |this, cx| {
                    this.sidebar_motion_mut(side).active_drag =
                        std::rc::Rc::downgrade(&drag.revision);
                    cx.notify();
                });
                cx.new(|_| Invisible)
            },
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() == 2 {
                let width = match side {
                    Side::Tabs => &mut this.tabs_sidebar_width,
                    Side::Files => &mut this.files_sidebar_width,
                };
                *width = gentle_core::workspaces::SIDEBAR_DEFAULT_WIDTH;
                this.schedule_save(cx);
                cx.notify();
            }
        }))
        .tooltip(|window, cx| {
            Tooltip::new(language::text(cx, "workspace.sidebar.resize")).build(window, cx)
        })
    }

    fn resize_sidebar(
        &mut self,
        event: &DragMoveEvent<SidebarDrag>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // The row survives the handle unmounting. A missed mouse-up can
        // leave GPUI's active payload in place even when left is no longer held.
        let drag = event.drag(cx);
        if drag.owner != cx.entity_id() {
            return;
        }
        let scale = f32::from(window.rem_size()) / 16.;
        let x = event.event.position.x;
        let left_rail = self.layout_profiles.current().has(ToolPlacement::Left);
        let right_rail = self.layout_profiles.current().has(ToolPlacement::Right);
        let (distance, open, revision) = match drag.side {
            Side::Tabs if self.sidebar_compact => return,
            Side::Tabs => (
                x - event.bounds.left(),
                self.navigation_visible(),
                self.tabs_sidebar_motion.revision,
            ),
            Side::Files if self.right_sidebar_view().is_some() => (
                event.bounds.right() - x,
                self.sidebar_visible,
                self.files_sidebar_motion.revision,
            ),
            Side::Files => return,
        };
        // Manual toggles take precedence over any in-flight gesture.
        if drag.revision.get() != revision {
            return;
        }
        // The row's horizontal padding is 6 px at 100% interface scale.
        let rail = if (matches!(drag.side, Side::Files) && right_rail)
            || (matches!(drag.side, Side::Tabs) && left_rail)
        {
            right_sidebar::ACTIVITY_BAR_WIDTH + 6.
        } else {
            0.
        };
        let pointer = f32::from(distance) / scale - 6. - rail;
        let window_width = f32::from(window.viewport_size().width) / scale;
        let effective =
            self.responsive_geometry(window_width, scale, std::time::Instant::now(), cx);
        let side = drag.side;
        let rendered_width = match side {
            Side::Tabs if effective.compact => return,
            Side::Tabs => effective.tabs.0,
            Side::Files => effective.files.0,
        };
        let held = event.event.pressed_button == Some(MouseButton::Left);
        let action = drag
            .gesture
            .borrow_mut()
            .update(pointer, window_width, open, held);
        let drag_revision = drag.revision.clone();
        let saved = match side {
            Side::Tabs => self.tabs_sidebar_width,
            Side::Files => self.files_sidebar_width,
        };
        if rendered_width > 0.
            && !(saved > rendered_width && pointer >= rendered_width)
            && let Some(w) = drag_saved_width(action, pointer, window_width, saved)
        {
            match side {
                Side::Tabs => self.resize_tab_sidebar(w, cx),
                Side::Files if saved != w => {
                    self.files_sidebar_width = w;
                    self.schedule_save(cx);
                    cx.notify();
                }
                Side::Files => {}
            }
        }
        if !held {
            self.sidebar_motion_mut(side).active_drag = Default::default();
            cx.notify();
        }
        drag_revision.set(match side {
            Side::Tabs => self.tabs_sidebar_motion.revision,
            Side::Files => self.files_sidebar_motion.revision,
        });
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("Workspace");
        self.follow_bot_launches(window, cx);
        // Tabs opened since the last frame get their opening stamp.
        self.sync_tab_stamps();
        self.expire_tab_anchor();
        // Follow keyboard focus into panes (a terminal focused by its own click).
        let inside = self.tab().and_then(|tab| {
            // The native page can own the keyboard while GPUI remembers the previous handle.
            self.stages
                .iter()
                .find_map(|s| s.focused_native_pane(tab, cx))
                .or_else(|| {
                    tab.leaves().into_iter().find(|id| {
                        self.panes
                            .get(id)
                            .is_some_and(|p| p.item.focus.contains_focused(window, cx))
                    })
                })
        });
        if let Some(inside) = inside
            && Some(inside) != self.focused_pane()
            && let Some(tab) = self.tab_mut()
        {
            tab.state.set_focused(inside);
        }
        self.sync_sidebar_cwd(cx);
        self.sync_docked(window, cx);
        let has_files_sidebar = self.sidebar.is_some();
        let has_right_panel = self.right_sidebar_view().is_some();
        let profile = self.layout_profiles.current();
        let vertical_tabs = profile.vertical_tabs();
        let horizontal_tabs = profile.horizontal_tabs();
        let left_rail = profile.has(ToolPlacement::Left);
        let right_rail = profile.has(ToolPlacement::Right);
        let title_utilities = profile.title_utilities;
        let original_controls = profile.original_controls;
        let profile_has_title = profile.has(ToolPlacement::Title);
        let navigation_visible = self.tabs_sidebar_visible();
        // Agents is owned by a session but uses the same workspace modal layer.
        let agents_session = if self.overlay.is_none() {
            self.agents_overlay_session(cx)
        } else {
            None
        };
        // First-run screens keep their original full-window presentation.
        let workspace_modal = agents_session.is_some()
            || self.overlay.as_ref().is_some_and(|(overlay, _)| {
                !matches!(overlay, Overlay::Onboarding(_) | Overlay::Welcome(_))
            });
        let scale = f32::from(window.rem_size()) / 16.;
        let window_px_at_100 = f32::from(window.viewport_size().width) / scale;
        let now = std::time::Instant::now();
        let tabs_moving = self.tabs_sidebar_motion.advance(now, cx.reduce_motion());
        let files_moving = self.files_sidebar_motion.advance(now, cx.reduce_motion());
        if tabs_moving || (files_moving && has_right_panel) {
            ui::request_animation_frame(window);
        }
        let plan = self.responsive_plan(window_px_at_100, scale, now, cx);
        let geometry = plan.layout;
        let (tabs_width, tabs_gap) = geometry.tabs;
        let (files_width, files_gap) = geometry.files;
        let right_overlay =
            self.sidebar_visible && plan.overlay == Some(responsive::Auxiliary::Right);
        let maximized = self.maximized_browser(cx);
        let browser_pane_zoom = self.browser_pane_zoom();
        let show_other_cards = maximized.is_none() && browser_pane_zoom.is_none();
        let active_overlay = plan.overlay.filter(|kind| match kind {
            responsive::Auxiliary::Right => self.sidebar_visible,
            responsive::Auxiliary::Browser => show_other_cards,
            responsive::Auxiliary::Devices => true,
        });
        self.files_sidebar_motion.suspended =
            self.sidebar_visible && files_width == 0. && !right_overlay;
        let rail_width = responsive::ROW_GAP + right_sidebar::ACTIVITY_BAR_WIDTH;
        let floating_left =
            responsive::ROW_GAP + if left_rail { rail_width } else { 0. } + tabs_width + tabs_gap;
        let floating_right = responsive::ROW_GAP + if right_rail { rail_width } else { 0. };
        let floating_width = (window_px_at_100 - floating_left - floating_right).max(0.);
        self.apply_responsive_docks(
            plan,
            (
                floating_width * scale,
                f32::from(window.viewport_size().height),
                TITLE_BAR_HEIGHT * scale,
            ),
            browser_pane_zoom,
            cx,
        );
        let tabs_resizing = self.sidebar_drag_active(Side::Tabs, cx);
        let files_resizing = self.sidebar_drag_active(Side::Files, cx);
        let files_sidebar = self.right_sidebar_view().filter(|_| files_width > 0.);
        let floating_sidebar = self.right_sidebar_view().filter(|_| right_overlay);
        self.sync_agents_dock(
            self.sidebar_agents_active && (files_sidebar.is_some() || floating_sidebar.is_some()),
            cx,
        );
        let overlay_width = self.files_sidebar_width.min(floating_width);
        // Native web views would cover a screen or a dialog opened over
        // them, and swallow the pointer while a pane is dragged over them;
        // device cards stop capturing while covered.
        let covered = self.covered(agents_session.is_some(), window, cx);
        // Toasts draw over the pages as well; they don't end pane mode or
        // the leader guide, so they only count for the native views.
        let pages_covered = covered || !window.notifications(cx).is_empty();
        // A sidebar floating over the panes covers them too, so pane mode
        // ends when one opens.
        let away = covered || active_overlay.is_some() || !window.is_window_active();
        self.sync_pane_mode(away, window, cx);
        // The agent on screen needs no bell: what it reported, you see (not
        // under a card that fills the window). Read before the bell draws,
        // so its count is already right this frame.
        if !away
            && !self.card_maximized(cx)
            && let Some(id) = self.focused_pane()
        {
            self.read_notices_of(id, cx);
        }
        // The leader guide keeps its own focus; anything that covers the
        // window or takes focus away cancels it (Esc handled in the guide).
        if self.leader.is_some()
            && (covered || !window.is_window_active() || !self.pane_mode_focus.is_focused(window))
        {
            self.cancel_leader(window, cx);
        }
        let tabs_listed = self.tab_layout == TabLayout::Vertical
            && !geometry.compact
            && tabs_width > 0.
            && !covered;
        self.sync_tab_list(tabs_listed, window, cx);
        let maximized_id = maximized.as_ref().map(|panel| panel.entity_id());
        self.devices.update(cx, |panel, cx| {
            let concealed = pages_covered
                || maximized_id.is_some()
                || panel.responsive_suspended()
                || active_overlay.is_some_and(|kind| kind != responsive::Auxiliary::Devices);
            panel.set_covered(concealed, cx);
        });
        let workspace = cx.entity().downgrade();
        self.sync_web_views(
            pages_covered || active_overlay.is_some() || maximized_id.is_some(),
            cx,
        );
        let (devices_docked, devices_floating, devices_overlay) = {
            let panel = self.devices.read(cx);
            let docked = panel.mode() == crate::shared::floating::Mode::Docked;
            let visible = panel.visible() && !panel.responsive_suspended();
            (
                visible && docked,
                visible && !docked && !panel.responsive_floating(),
                visible && panel.responsive_floating(),
            )
        };
        // Browser cards: floating over the window, or docked in a column at
        // its right, whose divider may be being dragged.
        let (floating_stages, browser_overlay, browser_dock) = if show_other_cards {
            (
                self.stages
                    .iter()
                    .filter_map(|stage| stage.element(cx))
                    .collect::<Vec<_>>(),
                self.stages
                    .iter()
                    .find_map(|stage| stage.responsive_element(cx)),
                self.render_browser_dock(plan.browser_width * scale, cx),
            )
        } else {
            (Vec::new(), None, None)
        };
        let browser_dock_drag = if plan.browser_width > 0. {
            self.browser_dock_drag_layer(cx)
        } else {
            None
        };
        // While the surge plays, the window shakes before the rose hatches:
        // the root moves in place and asks for the next frame, so the element
        // tree (and every element's state) stays the same.
        let (shake_x, shake_y) = match self.surge {
            Some((_, started, level)) => {
                ui::request_animation_frame(window);
                crate::shared::surge::shake_at(started.elapsed(), level)
            }
            None => (0., 0.),
        };
        let workspace = v_flex()
            .size_full()
            .text_color(ui::fg())
            // Only an empty workspace and an overlay without a focusable root
            // of its own (`show_overlay`) need the root to own the keyboard: a
            // pane's own focusable elements take it in every other state, and
            // an unconditional grab here would steal focus from a pane when
            // the pointer hits blank chrome.
            .when(self.tab().is_none() || self.overlay.is_some(), |root| {
                root.track_focus(&self.focus)
            })
            // A click in a web page (a device, the browser card) takes the
            // keyboard away from GPUI; any click that reaches GPUI takes it back.
            .capture_any_mouse_down(|_, window, _| {
                crate::features::browser::reclaim_keyboard(window)
            })
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_open_remote_session))
            .on_action(cx.listener(Self::on_browse_machine))
            .on_action(cx.listener(Self::on_show_in_pane))
            .on_action(cx.listener(Self::on_close_viewer))
            .on_action(cx.listener(Self::on_open_commit_diff))
            .on_action(cx.listener(Self::on_open_machine_diff))
            .on_action(cx.listener(Self::on_open_machine_file))
            .on_action(cx.listener(Self::on_ask_agent))
            .on_action(cx.listener(Self::on_open_terminal_at))
            .on_action(cx.listener(Self::on_open_machine_terminal))
            .on_action(cx.listener(Self::on_new_terminal_tab))
            .on_action(cx.listener(Self::on_new_canvas_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_activate_tab1))
            .on_action(cx.listener(Self::on_activate_tab2))
            .on_action(cx.listener(Self::on_activate_tab3))
            .on_action(cx.listener(Self::on_activate_tab4))
            .on_action(cx.listener(Self::on_activate_tab5))
            .on_action(cx.listener(Self::on_activate_tab6))
            .on_action(cx.listener(Self::on_activate_tab7))
            .on_action(cx.listener(Self::on_activate_tab8))
            .on_action(cx.listener(Self::on_activate_tab9))
            .on_action(cx.listener(Self::on_next_workspace))
            .on_action(cx.listener(Self::on_prev_workspace))
            .on_action(
                cx.listener(|this, _: &GoToWorkspace1, w, cx| this.go_to_workspace(1, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace2, w, cx| this.go_to_workspace(2, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace3, w, cx| this.go_to_workspace(3, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace4, w, cx| this.go_to_workspace(4, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace5, w, cx| this.go_to_workspace(5, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace6, w, cx| this.go_to_workspace(6, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace7, w, cx| this.go_to_workspace(7, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace8, w, cx| this.go_to_workspace(8, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GoToWorkspace9, w, cx| this.go_to_workspace(9, w, cx)),
            )
            .on_action(cx.listener(Self::on_next_agent))
            .on_action(cx.listener(Self::on_prev_agent))
            .on_action(cx.listener(Self::on_focus_composer))
            .on_action(cx.listener(Self::on_focus_files))
            .on_action(cx.listener(Self::on_focus_changes))
            .on_action(cx.listener(Self::on_split_right))
            .on_action(cx.listener(Self::on_tile_pane))
            .on_action(
                cx.listener(|this, _: &TogglePaneZoom, window, cx| {
                    this.toggle_pane_zoom(window, cx)
                }),
            )
            .on_action(cx.listener(Self::on_split_down))
            .on_action(cx.listener(Self::on_new_agent_pane))
            .on_action(cx.listener(Self::on_new_terminal_pane))
            .on_action(cx.listener(Self::on_close_pane))
            .on_action(cx.listener(Self::on_reopen_closed))
            .on_action(cx.listener(Self::on_focus_next_pane))
            .on_action(cx.listener(Self::on_focus_prev_pane))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_compact_sidebar))
            .on_action(cx.listener(Self::on_browse_tabs))
            .on_action(cx.listener(Self::on_open_providers))
            .on_action(cx.listener(Self::on_open_sessions))
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_open_workspaces))
            .on_action(cx.listener(Self::on_open_explorer))
            .on_action(cx.listener(Self::on_close_overlay))
            .on_action(cx.listener(Self::on_focus_pane_left))
            .on_action(cx.listener(Self::on_focus_pane_right))
            .on_action(cx.listener(Self::on_focus_pane_up))
            .on_action(cx.listener(Self::on_focus_pane_down))
            .on_action(cx.listener(Self::on_resize_pane_left))
            .on_action(cx.listener(Self::on_resize_pane_right))
            .on_action(cx.listener(Self::on_resize_pane_up))
            .on_action(cx.listener(Self::on_resize_pane_down))
            .on_action(cx.listener(Self::on_split_left))
            .on_action(cx.listener(Self::on_split_up))
            .on_action(cx.listener(Self::on_toggle_pane_mode))
            .on_action(cx.listener(Self::on_exit_pane_mode))
            .key_context(if self.pane_mode {
                "GentleWorkspace pane_mode"
            } else {
                "GentleWorkspace"
            })
            .when(self.leader.is_some(), |this| {
                this.track_focus(&self.pane_mode_focus)
            })
            .when(self.pane_mode, |this| {
                this.track_focus(&self.pane_mode_focus)
                    .capture_key_down(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                        if this.pane_mode {
                            cx.stop_propagation();
                        }
                    }))
            })
            .relative()
            .left(px(shake_x))
            .top(px(shake_y))
            // Prepaint has measured every card and the active tooltip by the
            // time paint runs. Moving a float must not use last frame's bounds.
            .when(!self.stages.is_empty(), |root| {
                root.child(
                    canvas(
                        {
                            // First child: runs before any card measures itself.
                            let workspace = workspace.clone();
                            move |_, _, cx| {
                                let _ =
                                    workspace.update(cx, |this, cx| this.forget_card_bounds(cx));
                            }
                        },
                        move |_, _, _, cx| {
                            let _ = workspace.update(cx, |this, cx| {
                                this.set_stages_covered(
                                    pages_covered,
                                    active_overlay,
                                    maximized_id,
                                    browser_pane_zoom,
                                    cx,
                                );
                                // A screen or dialog over the window covers the cards.
                                if covered {
                                    this.forget_card_bounds(cx);
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .child(
                TitleBar::new()
                    // Linux draws its own close button, which would remove
                    // the window without the platform's should-close check.
                    .on_close_window(
                        cx.listener(|this, _, window, cx| this.request_quit(window, cx)),
                    )
                    .h(rems(TITLE_BAR_HEIGHT / 16.))
                    .bg(gpui_kit::transparent_black())
                    .child(
                        h_flex()
                            // Fill gpui-component's bar without counting toward
                            // its width: `w_full` there resolves against the
                            // content and pushed the buttons out of the window.
                            .flex_1()
                            .w_0()
                            .min_w_0()
                            .pr_2()
                            .gap_3()
                            .justify_between()
                            .child(
                                h_flex()
                                    .id("title-bar-chip-strip")
                                    .gap_2()
                                    .flex_1()
                                    // Width 0: the tabs take what the buttons leave.
                                    .w_0()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.open_empty_area_menu(event.position, window, cx);
                                        }),
                                    )
                                    .child(self.render_workspace_chip(cx))
                                    // New tabs sit at the sidebar's foot (Agent,
                                    // Terminal) and on each rail workspace's +.
                                    .when(vertical_tabs, |row| {
                                        row.child(
                                            Self::new_workspace_button(
                                                "title-new-workspace",
                                                IconName::Plus,
                                                cx,
                                            )
                                            // Keep clicks on the button from turning into
                                            // window drags, as on the workspace chip:
                                            // `occlude` hides it from Windows' title-bar
                                            // hit test, and stopping the mouse-down keeps
                                            // TitleBar from starting a move.
                                            .occlude()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .debug_selector(|| "title-new-workspace".into()),
                                        )
                                    })
                                    .when(horizontal_tabs, |row| {
                                        row.child(
                                            div()
                                                .flex_none()
                                                .w(px(1.))
                                                .h(rems(14. / 16.))
                                                .bg(ui::border()),
                                        )
                                        .child(self.render_tabs(cx))
                                    }),
                            )
                            .child(
                                h_flex()
                                    .debug_selector(|| "title-bar-actions".into())
                                    .flex_none()
                                    .gap_1()
                                    // Without this, Windows answers clicks on these
                                    // buttons as title-bar drags (HTCAPTION).
                                    .occlude()
                                    .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    // First in this group, which never shrinks: the
                                    // tabs to its left yield before it does.
                                    .children(self.render_host_chip(cx))
                                    // Tern keeps pane layout in the title bar, so
                                    // panes carry no header: one menu acts on the
                                    // focused pane, each entry with its shortcut.
                                    .when(title_utilities && self.tab().is_some(), |d| {
                                        d.child(self.render_layout_menu(cx)).child(
                                            div()
                                                .w(px(1.))
                                                .h(rems(14. / 16.))
                                                .mx_1()
                                                .bg(ui::border()),
                                        )
                                    })
                                    .when(self.pane_mode, |d| {
                                        d.child(
                                            h_flex()
                                                .gap_1()
                                                .child(ui::chip(
                                                    language::text(cx, "workspace.pane_mode"),
                                                    ui::petal(),
                                                ))
                                                .child(ui::kbd("esc")),
                                        )
                                        .child(
                                            div()
                                                .w(px(1.))
                                                .h(rems(14. / 16.))
                                                .mx_1()
                                                .bg(ui::border()),
                                        )
                                    })
                                    .when_some(
                                        crate::features::app_update::badge(cx),
                                        |d, (label, tip)| {
                                            d.child(
                                                div()
                                                    .id("app-update-pill")
                                                    .cursor_pointer()
                                                    .hover(|s| s.opacity(0.8))
                                                    .tooltip(move |window, cx| {
                                                        Tooltip::new(tip.clone()).build(window, cx)
                                                    })
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.open_app_updates(window, cx)
                                                    }))
                                                    .child(ui::chip(label, ui::accent())),
                                            )
                                        },
                                    )
                                    .when(title_utilities || self.music.read(cx).is_open(), |d| {
                                        d.children(crate::features::music::title_button(
                                            &self.music,
                                            cx,
                                        ))
                                    })
                                    .when(title_utilities && original_controls, |d| {
                                        d.children(self.render_devices_button(cx))
                                    })
                                    .children(self.render_tray(cx))
                                    // CPU, GPU and RAM now, always shown,
                                    // right before the bell.
                                    .children(crate::features::sysmon::chip(cx))
                                    .when(title_utilities, |d| {
                                        d.child({
                                            let weak = cx.entity().downgrade();
                                            div()
                                                .debug_selector(|| "title-bar-bell".into())
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .child(notices::bell(
                                                    &self.notices,
                                                    Rc::new({
                                                        let weak = weak.clone();
                                                        move |pane, window, cx| {
                                                            let _ = weak.update(cx, |this, cx| {
                                                                this.reveal_pane(pane, window, cx)
                                                            });
                                                        }
                                                    }),
                                                    Rc::new(move |origin, cx| {
                                                        weak.upgrade().map_or(
                                                            notices::Reach::Open,
                                                            |this| {
                                                                this.read(cx).notice_reach(origin)
                                                            },
                                                        )
                                                    }),
                                                    cx,
                                                ))
                                        })
                                    })
                                    .when(profile_has_title, |d| {
                                        d.child(self.render_title_shortcuts(cx))
                                    })
                                    .child(
                                        ActionButton::new("open-floating-terminal")
                                            .debug_selector(|| "title-floating-terminal".into())
                                            .ghost()
                                            .xsmall()
                                            .icon(Icon::new(IconName::SquareTerminal))
                                            .tooltip(ui::with_action_keys(
                                                &language::text(
                                                    cx,
                                                    "workspace.floating_terminal.open",
                                                ),
                                                &ToggleFloatingTerminal,
                                                None,
                                                cx,
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.on_toggle_floating_terminal(
                                                    &ToggleFloatingTerminal,
                                                    window,
                                                    cx,
                                                )
                                            })),
                                    )
                                    .child(
                                        ActionButton::new("open-palette")
                                            .ghost()
                                            .xsmall()
                                            .icon(Icon::new(IconName::Command))
                                            .tooltip(ui::with_action_keys(
                                                &language::text(cx, "workspace.palette.commands"),
                                                &OpenPalette,
                                                None,
                                                cx,
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.on_open_palette(&OpenPalette, window, cx)
                                            })),
                                    )
                                    // The screens behind one menu; it's lit while
                                    // one of them is open.
                                    .when(original_controls, |d| {
                                        d.child(self.render_screens_menu(cx))
                                    })
                                    .when(original_controls && has_files_sidebar, |d| {
                                        d.child(
                                            ActionButton::new("toggle-sidebar")
                                                .ghost()
                                                .xsmall()
                                                .icon(Icon::new(
                                                    if self.sidebar_visible
                                                        && !self.files_sidebar_motion.suspended
                                                    {
                                                        IconName::PanelRightClose
                                                    } else {
                                                        IconName::PanelRightOpen
                                                    },
                                                ))
                                                .tooltip(ui::with_action_keys(
                                                    &language::text(
                                                        cx,
                                                        if self.sidebar_visible
                                                            && !self.files_sidebar_motion.suspended
                                                        {
                                                            "workspace.sidebar.files_hide"
                                                        } else {
                                                            "workspace.sidebar.files_show"
                                                        },
                                                    ),
                                                    &ToggleSidebar,
                                                    None,
                                                    cx,
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.request_sidebar(window, cx)
                                                })),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .px_1p5()
                    .pb_1p5()
                    .gap_1p5()
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<SidebarDrag>, window, cx| {
                            this.resize_sidebar(event, window, cx);
                        },
                    ))
                    .when(left_rail, |row| {
                        if workspace_modal {
                            row.child(
                                div()
                                    .w(rems(right_sidebar::ACTIVITY_BAR_WIDTH / 16.))
                                    .flex_none(),
                            )
                        } else {
                            row.child(self.render_activity_bar(ToolPlacement::Left, cx))
                        }
                    })
                    // The vertical tab navigator remains independent of the Files panel.
                    .when(vertical_tabs && tabs_width > 0., |row| {
                        row.child(
                            div()
                                .id("vertical-tab-panel")
                                .debug_selector(|| "tabs-slide-row".into())
                                .w(rems(tabs_width / 16.))
                                .max_w(rems(tabs_width / 16.))
                                .min_w_0()
                                .mr(rems((tabs_gap - 6.) / 16.))
                                .flex_none()
                                .h_full()
                                .relative()
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.open_empty_area_menu(event.position, window, cx);
                                    }),
                                )
                                .child(sidebar_surface(
                                    Side::Tabs,
                                    crate::shared::panel_borders::edge(cx),
                                    self.render_tab_sidebar(geometry.compact, cx),
                                ))
                                .when(
                                    !geometry.compact
                                        && (tabs_resizing || (navigation_visible && !tabs_moving)),
                                    |column| column.child(self.sidebar_handle(Side::Tabs, cx)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .debug_selector(|| "sidebar-adjacent-body".into())
                            .child(self.render_body(window, cx))
                            .child(self.measure_conversation()),
                    )
                    .children(browser_dock)
                    .when(devices_docked, |row| row.child(self.devices.clone()))
                    // Ctrl/Cmd+B toggles the tool content; the rail stays visible.
                    .when_some(files_sidebar, |row, view| {
                        row.child(
                            div()
                                .id("files-sidebar-panel")
                                .debug_selector(|| "files-sidebar-panel".into())
                                .track_focus(&self.right_sidebar_focus)
                                // Include the 6 px divider inside this wrapper;
                                // the surface and overall row geometry stay put.
                                .w(rems((files_width + 6.) / 16.))
                                .max_w(rems((files_width + 6.) / 16.))
                                .min_w_0()
                                .ml(rems((files_gap - 12.) / 16.))
                                .pl_1p5()
                                .flex_none()
                                .h_full()
                                .relative()
                                .child(sidebar_surface(
                                    Side::Files,
                                    crate::shared::panel_borders::edge(cx),
                                    view.cached(StyleRefinement::default().size_full()),
                                ))
                                .when(
                                    files_resizing || (self.sidebar_visible && !files_moving),
                                    |column| column.child(self.sidebar_handle(Side::Files, cx)),
                                ),
                        )
                    })
                    .when(right_rail, |row| {
                        if workspace_modal {
                            row.child(
                                div()
                                    .w(rems(right_sidebar::ACTIVITY_BAR_WIDTH / 16.))
                                    .flex_none(),
                            )
                        } else {
                            row.child(self.render_activity_bar(ToolPlacement::Right, cx))
                        }
                    }),
            )
            .children(floating_stages)
            .when(devices_floating, |root| root.child(self.devices.clone()))
            .when_some(browser_overlay, |root, view| {
                root.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(rems(floating_left / 16.))
                        .right(rems(floating_right / 16.))
                        .child(view),
                )
            })
            .when(devices_overlay, |root| {
                root.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(rems(floating_left / 16.))
                        .right(rems(floating_right / 16.))
                        .child(self.devices.clone()),
                )
            })
            .when_some(floating_sidebar, |root, view| {
                root.child(
                    div()
                        .id("responsive-tool-overlay")
                        .track_focus(&self.right_sidebar_focus)
                        .absolute()
                        .top(rems((TITLE_BAR_HEIGHT + responsive::ROW_GAP) / 16.))
                        .bottom(rems(responsive::ROW_GAP / 16.))
                        .right(rems(
                            (responsive::ROW_GAP + if right_rail { rail_width } else { 0. }) / 16.,
                        ))
                        .w(rems(overlay_width / 16.))
                        .min_w_0()
                        .occlude()
                        .shadow(crate::shared::floating::shadow(false))
                        .child(sidebar_surface(
                            Side::Files,
                            crate::shared::panel_borders::edge(cx),
                            v_flex()
                                .size_full()
                                .child(
                                    h_flex().flex_none().justify_end().px_1().child(
                                        ActionButton::new("close-responsive-tool")
                                            .ghost()
                                            .xsmall()
                                            .icon(Icon::new(IconName::X))
                                            .tooltip(language::text(
                                                cx,
                                                "workspace.sidebar.hide_tool",
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_sidebar(window, cx);
                                            })),
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .min_w_0()
                                        .child(view.cached(StyleRefinement::default().size_full())),
                                ),
                        )),
                )
            })
            .children(maximized)
            .children(self.render_badge_picker(window, cx))
            .children(self.render_context_menu(cx))
            .children(
                self.which_key_hint(cx)
                    .map(|hint| which_key::panel(&hint, cx)),
            )
            .children(browser_dock_drag)
            // Dim the entire workspace body once. Insetting the scrim along
            // with the modal creates a visible rectangular edge in the gaps
            // beside rounded panels. The rails are painted above this layer.
            .when(workspace_modal, |root| {
                root.child(
                    div()
                        .absolute()
                        .top(rems(TITLE_BAR_HEIGHT / 16.))
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .child(ui::scrim("workspace-modal-scrim")),
                )
            })
            .children(self.overlay.as_ref().map(|(overlay, _)| {
                let (view, full_window) = match overlay {
                    Overlay::Providers(view) => (view.clone().into_any_element(), false),
                    Overlay::Sessions(view) => (view.clone().into_any_element(), false),
                    Overlay::Fork(view) => (view.clone().into_any_element(), false),
                    Overlay::Palette(view) => (view.clone().into_any_element(), false),
                    Overlay::Explorer(view) => (view.clone().into_any_element(), false),
                    Overlay::Usage(view) => (view.clone().into_any_element(), false),
                    Overlay::Memory(view) => (view.clone().into_any_element(), false),
                    Overlay::Docs(view) => (view.clone().into_any_element(), false),
                    Overlay::Settings(view) => (view.clone().into_any_element(), false),
                    Overlay::Profiles(view) => (view.clone().into_any_element(), false),
                    Overlay::Review(view) => (view.clone().into_any_element(), false),
                    // First-run screens still cover the whole window.
                    Overlay::Onboarding(view) => (view.clone().into_any_element(), true),
                    Overlay::Welcome(view) => (view.clone().into_any_element(), true),
                };
                if full_window {
                    return view;
                }
                // Only modal content and its hit-testing area are inset.
                // The full-width scrim is painted separately above the body.
                div()
                    .absolute()
                    .top(rems(TITLE_BAR_HEIGHT / 16.))
                    .left(rems(if left_rail {
                        (right_sidebar::ACTIVITY_BAR_WIDTH + 6.) / 16.
                    } else {
                        0.
                    }))
                    .right(rems(if right_rail {
                        (right_sidebar::ACTIVITY_BAR_WIDTH + 6.) / 16.
                    } else {
                        0.
                    }))
                    .bottom_0()
                    .child(view)
                    .into_any_element()
            }))
            .children(agents_session.and_then(|session| {
                let view = SessionView::agents_overlay(&session, cx)?;
                Some(
                    div()
                        .absolute()
                        .top(rems(TITLE_BAR_HEIGHT / 16.))
                        .left(rems(if left_rail {
                            (right_sidebar::ACTIVITY_BAR_WIDTH + 6.) / 16.
                        } else {
                            0.
                        }))
                        .right(rems(if right_rail {
                            (right_sidebar::ACTIVITY_BAR_WIDTH + 6.) / 16.
                        } else {
                            0.
                        }))
                        .bottom_0()
                        .child(view),
                )
            }))
            // Keep the same rail bounds as the row, above the continuous
            // scrim. No duplicated rail is mounted in the row in this state.
            .when(workspace_modal && left_rail, |root| {
                root.child(
                    div()
                        .absolute()
                        .top(rems(TITLE_BAR_HEIGHT / 16.))
                        .bottom(rems(6. / 16.))
                        .left(rems(6. / 16.))
                        .w(rems(right_sidebar::ACTIVITY_BAR_WIDTH / 16.))
                        .child(self.render_activity_bar(ToolPlacement::Left, cx)),
                )
            })
            .when(workspace_modal && right_rail, |root| {
                root.child(
                    div()
                        .absolute()
                        .top(rems(TITLE_BAR_HEIGHT / 16.))
                        .bottom(rems(6. / 16.))
                        .right(rems(6. / 16.))
                        .w(rems(right_sidebar::ACTIVITY_BAR_WIDTH / 16.))
                        .child(self.render_activity_bar(ToolPlacement::Right, cx)),
                )
            })
            .when_some(self.surge, |root, (run, _, level)| {
                root.child(crate::shared::surge::overlay(run, level))
            })
            .when_some(crate::features::hydration::playing(cx), |root, run| {
                root.child(crate::features::hydration::overlay(run, cx))
            });
        // Siblings: keys typed in the floating PTY never dispatch into the
        // screens, panes or workspace shortcuts underneath it.
        div()
            .relative()
            .size_full()
            .on_action(cx.listener(Self::on_toggle_floating_terminal))
            .child(workspace)
            .children(self.render_floating_terminal(cx))
    }
}

impl Workspace {
    /// The title bar's device panel button, while "Use devices" is on.
    fn render_devices_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !crate::features::devices::hub(cx).read(cx).prefs().enabled {
            return None;
        }
        let panel = self.devices.read(cx);
        let open = panel.visible() && !panel.responsive_suspended();
        Some(
            div()
                // Clicks here are not title-bar drags.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    ActionButton::new("title-devices")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Smartphone))
                        .when(open, |b| b.text_color(ui::petal()))
                        .tooltip(language::text(cx, "workspace.devices.tooltip"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.devices.update(cx, |panel, cx| panel.toggle(cx))
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::drag_saved_width;
    use gentle_core::workspaces::{SidebarGesture, shown_sidebar_width};
    use std::{
        cell::{Cell, RefCell},
        net::Ipv4Addr,
        path::PathBuf,
        rc::Rc,
    };

    use gentle_core::remote_host::RemoteHost;
    use gpui_kit::{
        AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, KeyBinding,
        Modifiers, MouseButton, ParentElement as _, Pixels, Render, Styled as _, TestAppContext,
        VisualTestContext, Window, WindowBounds, WindowOptions, div, point, px, size,
    };

    use super::super::{
        Category, OpenWorkspaces, Overlay, Space, Tab, TabLayout, TabState, Workspace,
        tab_panel::tests::with_workspace,
    };
    use crate::features::workspaces::{SavedPane, SavedTab};
    use crate::features::{remote, sysmon};
    use crate::shared::pane::{PaneKind, PaneTree};
    use gentle_core::sysmon::Reading;

    /// The workspace view drawn as its window's root, `width` px wide at
    /// `scale` times the interface size, with one saved workspace or none.
    pub(in crate::features::workspace) fn drawn_workspace(
        cx: &mut TestAppContext,
        space: impl Into<Option<Space>>,
        width: f32,
        scale: f32,
    ) -> (Entity<Workspace>, VisualTestContext) {
        let slot: Rc<RefCell<Option<Entity<Workspace>>>> = Rc::default();
        let found = slot.clone();
        with_workspace(
            cx,
            space.into().into_iter().collect(),
            0,
            move |_, _, cx| *found.borrow_mut() = Some(cx.entity()),
        );
        let workspace = slot.borrow_mut().take().unwrap();
        cx.update(|cx| {
            crate::shared::themes::init(cx);
            crate::shared::backdrop::init(cx);
            crate::features::browser::init(cx);
            crate::features::app_update::init(cx);
            crate::features::hydration::init(cx);
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(width), px(600.)),
            ))),
            ..Default::default()
        };
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |_, _| workspace.clone()))
            .unwrap();
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, _| window.set_rem_size(px(16. * scale)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        (workspace, cx)
    }

    /// A workspace drawn as its window's root, `width` px wide at `scale`
    /// times the interface size, with more long-named tabs than the title
    /// bar has room for.
    fn title_bar(cx: &mut TestAppContext, width: f32, scale: f32) -> VisualTestContext {
        let mut space = Space::new("A workspace with a long name".into(), std::env::temp_dir());
        space.tabs = (1..=12)
            .map(|id| Tab {
                id,
                pinned: false,
                state: TabState::Unbuilt(SavedTab {
                    layout: PaneTree::Leaf(SavedPane {
                        kind: PaneKind::Terminal,
                        cwd: std::env::temp_dir(),
                        path: None,
                        session: None,
                        title: Some(format!("A terminal tab with a long title {id}")),
                        served: None,
                    }),
                    pinned: false,
                    focused: 0,
                    stamps: Default::default(),
                }),
            })
            .collect();
        drawn_workspace(cx, space, width, scale).1
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    /// A folder for the host's settings and files, removed after.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "gentle-host-chip-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// Remote access, off, with its files here.
        fn load(&self, cx: &mut VisualTestContext) {
            let (store, dir) = (self.0.join("settings.json"), self.0.join("remote"));
            cx.update(|_, cx| remote::load(Some(store), Some(dir), false, cx));
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn host(enabled: bool) -> RemoteHost {
        RemoteHost {
            enabled,
            listen: Ipv4Addr::LOCALHOST.into(),
            port: 47470,
            reach: "127.0.0.1".into(),
        }
    }

    /// Choose `setting`, and hear this machine's server listen as it says.
    fn set(setting: RemoteHost, cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            let hosting = pi_rpc::remote::relay::Hosting {
                setting: pi_rpc::remote::relay::HostSetting {
                    enabled: setting.enabled,
                    address: setting.listen,
                    port: setting.port,
                },
                listening: setting.enabled.then(|| setting.socket_addr()),
                error: None,
                request: None,
                tailnet: None,
            };
            remote::set(setting, cx);
            remote::heard_from_this_machine(&pi_rpc::remote::relay::hosting(&hosting), cx);
        });
        draw(cx);
    }

    /// `selector`'s bounds when it is drawn whole inside the window.
    fn shown_whole(selector: &'static str, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
        let bounds = cx.debug_bounds(selector)?;
        let window = cx.update(|window, _| window.viewport_size());
        assert!(bounds.size.width > px(0.), "{selector} has no width");
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= window.width,
            "{selector} at {bounds:?} is cut off in a {window:?} window"
        );
        Some(bounds)
    }

    #[gpui_kit::test]
    fn the_host_chip_shows_only_while_listening(cx: &mut TestAppContext) {
        let mut cx = title_bar(cx, 1280., 1.);
        let scratch = Scratch::new("toggle");
        // Without remote access, and with it off: no chip.
        assert!(cx.debug_bounds("remote-host-chip").is_none());
        scratch.load(&mut cx);
        draw(&mut cx);
        assert!(cx.debug_bounds("remote-host-chip").is_none());

        let on = host(true);
        set(on.clone(), &mut cx);
        assert!(shown_whole("remote-host-chip", &mut cx).is_some());

        set(
            RemoteHost {
                enabled: false,
                ..on
            },
            &mut cx,
        );
        assert!(cx.debug_bounds("remote-host-chip").is_none());
    }

    #[gpui_kit::test]
    fn the_host_chip_stays_whole_in_narrow_and_wide_windows(cx: &mut TestAppContext) {
        let scratch = Scratch::new("sizes");
        let on = host(true);
        // 720 px is the window's minimum width.
        for width in [720., 1280.] {
            for scale in [0.8, 1., 1.5] {
                let mut cx = title_bar(cx, width, scale);
                scratch.load(&mut cx);
                set(on.clone(), &mut cx);
                assert!(
                    shown_whole("remote-host-chip", &mut cx).is_some(),
                    "{width} px at {scale}"
                );
                assert!(shown_whole("title-bar-actions", &mut cx).is_some());
                // Leave the port for the next window.
                set(
                    RemoteHost {
                        enabled: false,
                        ..on.clone()
                    },
                    &mut cx,
                );
            }
        }
    }

    #[gpui_kit::test]
    fn without_a_host_the_title_bar_actions_keep_their_place(cx: &mut TestAppContext) {
        let mut cx = title_bar(cx, 720., 1.);
        let before = shown_whole("title-bar-actions", &mut cx).expect("the action group");
        let scratch = Scratch::new("actions");
        scratch.load(&mut cx);
        draw(&mut cx);
        assert_eq!(cx.debug_bounds("title-bar-actions"), Some(before));

        // The chip joins the group and only adds its own width and a gap.
        let on = host(true);
        set(on.clone(), &mut cx);
        let chip = shown_whole("remote-host-chip", &mut cx).unwrap();
        let with_chip = shown_whole("title-bar-actions", &mut cx).unwrap();
        let gap = cx.update(|window, _| gpui::rems(0.25).to_pixels(window.rem_size()));
        // Within a pixel: edges snap to whole pixels.
        let near = |a: Pixels, b: Pixels| (a - b).abs() <= px(1.);
        assert!(near(with_chip.right(), before.right()));
        assert!(
            near(
                with_chip.size.width,
                before.size.width + chip.size.width + gap
            ),
            "before: {before:?}, chip: {chip:?}, with chip: {with_chip:?}"
        );
        set(
            RemoteHost {
                enabled: false,
                ..on
            },
            &mut cx,
        );
        assert_eq!(cx.debug_bounds("title-bar-actions"), Some(before));
    }

    /// A reading with every value, GPU included.
    fn full(cpu: u8, gpu: u8, ram: u8) -> Reading {
        Reading {
            cpu: Some(cpu),
            gpu: Some(gpu),
            ram: Some(ram),
        }
    }

    /// The title bar with the system monitor running, showing `reading`.
    fn monitored(
        cx: &mut TestAppContext,
        width: f32,
        scale: f32,
        reading: Reading,
    ) -> VisualTestContext {
        let mut cx = title_bar(cx, width, scale);
        cx.update(|_, cx| sysmon::start(cx));
        draw(&mut cx);
        read(reading, &mut cx);
        cx
    }

    /// The monitor shows `reading`, as if just sampled.
    fn read(reading: Reading, cx: &mut VisualTestContext) {
        cx.update(|_, cx| sysmon::show(reading, cx));
        draw(cx);
    }

    #[gpui_kit::test]
    fn the_system_monitor_chip_sits_beside_the_bell(cx: &mut TestAppContext) {
        let mut cx = monitored(cx, 1280., 1., full(12, 25, 61));
        let chip = shown_whole("sysmon-chip", &mut cx).expect("the monitor chip");
        let bell = shown_whole("title-bar-bell", &mut cx).expect("the bell");
        let actions = shown_whole("title-bar-actions", &mut cx).unwrap();
        // In the action group, right before the bell, one gap apart.
        assert!(chip.left() >= actions.left() && chip.right() <= actions.right());
        let gap = cx.update(|window, _| gpui::rems(0.25).to_pixels(window.rem_size()));
        assert!(
            ((bell.left() - chip.right()) - gap).abs() <= px(1.),
            "chip: {chip:?}, bell: {bell:?}"
        );
    }

    #[gpui_kit::test]
    fn the_system_monitor_chip_stays_whole_in_narrow_and_wide_windows(cx: &mut TestAppContext) {
        // 720 px is the window's minimum width; a GPU reading is the widest.
        for width in [720., 1280.] {
            for scale in [0.8, 1., 1.5] {
                let mut cx = monitored(cx, width, scale, full(100, 100, 100));
                for selector in ["sysmon-chip", "title-bar-bell", "title-bar-actions"] {
                    assert!(
                        shown_whole(selector, &mut cx).is_some(),
                        "{selector} at {width} px, {scale}"
                    );
                }
            }
        }
    }

    #[gpui_kit::test]
    fn the_system_monitor_chip_keeps_the_title_bar_actions_in_place(cx: &mut TestAppContext) {
        let mut cx = monitored(cx, 720., 1., full(0, 0, 0));
        let chip = shown_whole("sysmon-chip", &mut cx).unwrap();
        let bell = shown_whole("title-bar-bell", &mut cx).unwrap();
        let actions = shown_whole("title-bar-actions", &mut cx).unwrap();
        // Values from 0 to 100, and CPU before its second sample, keep the
        // chip's width: nothing in the title bar moves as they change.
        let pending_cpu = Reading {
            cpu: None,
            ..full(37, 5, 61)
        };
        for reading in [full(100, 100, 100), full(7, 42, 99), pending_cpu] {
            read(reading, &mut cx);
            assert_eq!(cx.debug_bounds("sysmon-chip"), Some(chip), "{reading:?}");
            assert_eq!(cx.debug_bounds("title-bar-bell"), Some(bell), "{reading:?}");
            assert_eq!(
                cx.debug_bounds("title-bar-actions"),
                Some(actions),
                "{reading:?}"
            );
        }

        // Without a GPU value the chip drops that segment: it narrows
        // toward the bell, which stays put with everything right of it.
        let no_gpu = Reading {
            gpu: None,
            ..full(12, 0, 61)
        };
        read(no_gpu, &mut cx);
        let narrow = shown_whole("sysmon-chip", &mut cx).unwrap();
        let with_less = shown_whole("title-bar-actions", &mut cx).unwrap();
        assert!(narrow.size.width < chip.size.width);
        assert!((narrow.right() - chip.right()).abs() <= px(1.));
        assert_eq!(cx.debug_bounds("title-bar-bell"), Some(bell));
        assert!((with_less.right() - actions.right()).abs() <= px(1.));
        assert!(
            ((actions.size.width - with_less.size.width) - (chip.size.width - narrow.size.width))
                .abs()
                <= px(1.),
            "actions: {actions:?} → {with_less:?}, chip: {chip:?} → {narrow:?}"
        );

        // And it comes back when the GPU reports again.
        read(full(0, 0, 0), &mut cx);
        assert_eq!(cx.debug_bounds("sysmon-chip"), Some(chip));
        assert_eq!(cx.debug_bounds("title-bar-actions"), Some(actions));
    }

    #[gpui_kit::test]
    fn the_system_monitor_chip_stays_when_the_profile_hides_the_bell(cx: &mut TestAppContext) {
        let space = Space::new("A workspace".into(), std::env::temp_dir());
        let (workspace, mut cx) = drawn_workspace(cx, space, 720., 1.);
        cx.update(|_, cx| sysmon::start(cx));
        read(full(100, 100, 100), &mut cx);
        assert!(shown_whole("title-bar-bell", &mut cx).is_some());

        // The layout profile hides the title bar's utilities, bell included.
        workspace.update(&mut cx, |workspace, cx| {
            workspace.layout_profiles.current_mut().title_utilities = false;
            cx.notify();
        });
        draw(&mut cx);
        assert!(cx.debug_bounds("title-bar-bell").is_none());
        assert!(shown_whole("sysmon-chip", &mut cx).is_some());
        assert!(shown_whole("title-bar-actions", &mut cx).is_some());
    }

    #[test]
    fn drag_at_window_cap_preserves_saved_width() {
        // Tabs and Files both measure the pointer as a width from their outer
        // edge, so one rule covers both sidebars.
        let mut gesture = SidebarGesture::default();
        let saved = 420.;
        assert_eq!(shown_sidebar_width(saved, 800.), 320.);
        for pointer in [320., 370.] {
            let action = gesture.update(pointer, 800., true, true);
            assert_eq!(drag_saved_width(action, pointer, 800., saved), None);
        }
        let action = gesture.update(300., 800., true, true);
        assert_eq!(drag_saved_width(action, 300., 800., saved), Some(300.));
    }

    /// A root around the workspace that counts left mouse-downs bubbling
    /// past it. TitleBar's window-drag handler sits on that path (it starts
    /// a move on the next mouse-move), so a down reaching this probe also
    /// reached the bar: the HTCAPTION drag the title-bar + must not trigger.
    struct DragProbe {
        workspace: Entity<Workspace>,
        downs: Rc<Cell<usize>>,
    }

    impl Render for DragProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let downs = self.downs.clone();
            div()
                .id("drag-probe")
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    downs.set(downs.get() + 1);
                })
                .child(self.workspace.clone())
        }
    }

    /// An empty vertical-tabs workspace under [`DragProbe`], its root focus
    /// holding the keyboard as a real empty workspace does.
    fn probed_vertical_workspace(
        cx: &mut TestAppContext,
    ) -> (Entity<Workspace>, Rc<Cell<usize>>, VisualTestContext) {
        let slot: Rc<RefCell<Option<Entity<Workspace>>>> = Rc::default();
        let found = slot.clone();
        with_workspace(
            cx,
            vec![Space::new("A".into(), std::env::temp_dir())],
            0,
            move |_, _, cx| {
                *found.borrow_mut() = Some(cx.entity());
            },
        );
        let workspace = slot.borrow_mut().take().unwrap();
        cx.update(|cx| {
            crate::shared::themes::init(cx);
            crate::shared::backdrop::init(cx);
            crate::features::browser::init(cx);
            crate::features::app_update::init(cx);
            crate::features::hydration::init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-alt-k", OpenWorkspaces, None)]);
        });
        let downs = Rc::new(Cell::new(0usize));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(1000.), px(600.)),
            ))),
            ..Default::default()
        };
        let (window, _) = cx
            .update(|cx| {
                let probe = DragProbe {
                    workspace: workspace.clone(),
                    downs: downs.clone(),
                };
                gpui_kit::open_window(options, cx, move |_, cx| cx.new(|_| probe))
            })
            .unwrap();
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| {
            cx.set_reduce_motion(true);
            window.activate_window();
            workspace.update(cx, |ws, cx| {
                ws.set_tab_layout(TabLayout::Vertical, cx);
                ws.activate(0, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        (workspace, downs, cx)
    }

    /// #610: with vertical tabs the title-bar + was the one chip-strip
    /// control without the workspace chip's occlude + mouse-down stop, so
    /// pressing it reached TitleBar's drag handler: Windows answered
    /// HTCAPTION (the click was lost) and holding it moved the window. The
    /// press must stay on the button, and the click must open the switcher
    /// on Workspaces, as Ctrl+Alt+K and the sidebar + do.
    #[gpui_kit::test]
    fn title_new_workspace_press_does_not_reach_the_title_bar_drag(cx: &mut TestAppContext) {
        let (workspace, downs, mut cx) = probed_vertical_workspace(cx);
        let at = cx
            .debug_bounds("title-new-workspace")
            .expect("the title-bar + with vertical tabs")
            .center();
        // Press and hold: the down must not bubble into the bar's drag path.
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        assert_eq!(
            downs.get(),
            0,
            "left mouse-down on title-new-workspace reached the title bar's drag handler"
        );
        // Holding and moving must not start a window move: the test platform
        // panics in `start_window_move` if TitleBar ever asks for one.
        let moved = point(at.x + px(120.), at.y);
        cx.simulate_mouse_move(moved, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        // A plain click opens the palette on Workspaces.
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        workspace.read_with(&cx, |ws, cx| {
            let Some((Overlay::Palette(view), _)) = &ws.overlay else {
                panic!("the click opens the palette");
            };
            assert_eq!(view.read(cx).category(), Category::Workspaces);
        });
        assert_eq!(downs.get(), 0);
    }

    /// The other two ways to the same switcher keep working: the Ctrl+Alt+K
    /// shortcut and the sidebar + next to WORKSPACES.
    #[gpui_kit::test]
    fn shortcut_and_sidebar_plus_still_open_the_workspaces_palette(cx: &mut TestAppContext) {
        let (workspace, _downs, mut cx) = probed_vertical_workspace(cx);
        let assert_workspaces = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
            workspace.read_with(cx, |ws, cx| {
                let Some((Overlay::Palette(view), _)) = &ws.overlay else {
                    panic!("the palette opens on Workspaces");
                };
                assert_eq!(view.read(cx).category(), Category::Workspaces);
            });
        };
        // Ctrl+Alt+K from the workspace's root focus (an empty workspace).
        cx.simulate_keystrokes("ctrl-alt-k");
        cx.run_until_parked();
        assert_workspaces(&workspace, &mut cx);
        // Close it, then the sidebar + next to WORKSPACES.
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.close_overlay(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let at = cx
            .debug_bounds("sidebar-new-workspace")
            .expect("the sidebar + next to WORKSPACES")
            .center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        assert_workspaces(&workspace, &mut cx);
    }
}
