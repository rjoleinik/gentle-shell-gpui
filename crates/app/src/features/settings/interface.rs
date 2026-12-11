//! Presentation settings for Configuration → Appearance. The previews are
//! native, theme-aware elements derived from each saved preset, not images.

use crate::shared::button::ActionButton;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gentle_core::appearance_preview::Grid;

use super::layout::{control, section_described, setting, stacked, switch};
use super::previews::{Choice, Group, widen_note};
use super::{SettingsEvent, SettingsView};
use crate::features::workspaces::{
    LayoutPreset, LayoutProfile, LayoutProfiles, LayoutTool, TabLayout, ToolPlacement,
};
use crate::shared::{language, ui};

#[derive(Clone, Copy)]
struct LayoutDrag(LayoutTool);

struct DragLabel(SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(ui::raised())
            .text_sm()
            .child(self.0.clone())
    }
}

fn placement_icon(placement: ToolPlacement) -> IconName {
    match placement {
        ToolPlacement::Title => IconName::List,
        ToolPlacement::Left => IconName::PanelLeft,
        ToolPlacement::Right => IconName::PanelRight,
        ToolPlacement::Hidden => IconName::Command,
    }
}

fn preview_line(width: f32) -> Div {
    div()
        .w(relative(width))
        .h(rems(3. / 16.))
        .rounded_full()
        .bg(ui::muted().opacity(0.35))
}

fn preview_icon(icon: IconName) -> Icon {
    Icon::new(icon).xsmall().text_color(ui::muted())
}

/// Render the shortcuts in the order they will actually appear. Bound the
/// thumbnails so even a profile with every shortcut in one rail fits.
fn preview_shortcuts(
    profile: &LayoutProfile,
    placement: ToolPlacement,
    limit: usize,
) -> Vec<AnyElement> {
    let icons: Vec<_> = profile
        .shortcuts
        .iter()
        .filter(|shortcut| {
            shortcut.placement == placement
                && (placement == ToolPlacement::Title || !shortcut.tool.rail_footer())
        })
        .map(|shortcut| shortcut.tool.icon())
        .collect();
    let mut result: Vec<_> = icons
        .iter()
        .take(limit)
        .map(|icon| preview_icon(*icon).into_any_element())
        .collect();
    if icons.len() > limit {
        result.push(
            div()
                .text_size(rems(8. / 16.))
                .text_color(ui::faint())
                .child(format!("+{}", icons.len() - limit))
                .into_any_element(),
        );
    }
    result
}

fn preview_rail(profile: &LayoutProfile, placement: ToolPlacement) -> Div {
    v_flex()
        .w(rems(21. / 16.))
        .h_full()
        .flex_none()
        .items_center()
        .gap_1()
        .py_1()
        .rounded_md()
        .bg(ui::raised())
        .children(preview_shortcuts(profile, placement, 4))
        .child(div().flex_1().min_h_0())
        .children(
            profile
                .rail_tools(placement, true)
                .map(|tool| preview_icon(tool.icon())),
        )
}

/// A tool destination's miniature: the window with that place lit, holding
/// the tools placed there (Commands only: a palette over the window).
fn placement_preview(placement: ToolPlacement, tools: &[LayoutTool]) -> Div {
    // A row holds three icons; a rail two, so the count after them shows.
    let icons = |list: Div, shown: usize| {
        list.gap_0p5()
            .items_center()
            .children(
                tools
                    .iter()
                    .take(shown)
                    .map(|tool| preview_icon(tool.icon())),
            )
            .when(tools.len() > shown, |d| {
                d.child(
                    div()
                        .text_size(rems(8. / 16.))
                        .text_color(ui::faint())
                        .child(format!("+{}", tools.len() - shown)),
                )
            })
    };
    let lit = |place: ToolPlacement| {
        if place == placement {
            ui::accent().opacity(0.16)
        } else {
            ui::surface()
        }
    };
    let rail = |place: ToolPlacement| {
        v_flex()
            .w(rems(18. / 16.))
            .flex_none()
            .py_0p5()
            .rounded_sm()
            .bg(lit(place))
            .when(place == placement, |d| d.child(icons(v_flex(), 2)))
    };
    v_flex()
        .relative()
        .w_full()
        .h(rems(64. / 16.))
        .gap_0p5()
        .p_0p5()
        .rounded_md()
        .overflow_hidden()
        .bg(ui::panel())
        .child(
            h_flex()
                .h(rems(14. / 16.))
                .flex_none()
                .px_1()
                .justify_end()
                .rounded_sm()
                .bg(lit(ToolPlacement::Title))
                .when(placement == ToolPlacement::Title, |d| {
                    d.child(icons(h_flex(), 3))
                }),
        )
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .gap_0p5()
                .child(rail(ToolPlacement::Left))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .p_1()
                        .rounded_sm()
                        .bg(ui::well())
                        .child(preview_line(0.7))
                        .child(preview_line(0.45)),
                )
                .child(rail(ToolPlacement::Right)),
        )
        .when(placement == ToolPlacement::Hidden, |d| {
            d.child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .child(
                        icons(h_flex(), 3)
                            .px_1()
                            .py_0p5()
                            .rounded_md()
                            .bg(ui::popover_bg())
                            .border_1()
                            .border_color(ui::accent().opacity(0.45))
                            .child(preview_icon(IconName::Command)),
                    ),
            )
        })
}

/// The preset cards' miniature height (px at 100 %).
const PRESET_PREVIEW: f32 = 152.;

/// The tabs and navigator choices' miniature height (px at 100 %).
const CHOICE_PREVIEW: f32 = 112.;

/// An intentionally schematic miniature of the workspace. It follows the
/// same visibility rules as the window and uses only active theme tokens.
fn layout_preview(profile: &LayoutProfile, height: f32, cx: &App) -> Div {
    let horizontal = profile.horizontal_tabs();
    let vertical = profile.vertical_tabs();
    let navigation = profile.navigation_visible();
    let has_left = profile.has(ToolPlacement::Left);
    let has_right = profile.has(ToolPlacement::Right);

    v_flex()
        .w_full()
        .h(rems(height / 16.))
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(ui::border())
        .bg(ui::well())
        .overflow_hidden()
        .child(
            h_flex()
                .h(rems(23. / 16.))
                .flex_none()
                .px_1()
                .gap_1()
                .border_b_1()
                .border_color(ui::border())
                .bg(ui::surface())
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .overflow_hidden()
                        .when(horizontal, |d| {
                            d.child(
                                div()
                                    .w(rems(28. / 16.))
                                    .h(rems(12. / 16.))
                                    .rounded_sm()
                                    .bg(ui::accent().opacity(0.24))
                                    .border_1()
                                    .border_color(ui::accent().opacity(0.45)),
                            )
                            .child(
                                div()
                                    .w(rems(20. / 16.))
                                    .h(rems(12. / 16.))
                                    .rounded_sm()
                                    .bg(ui::raised()),
                            )
                            .child(preview_icon(IconName::Plus))
                        })
                        .when(vertical, |d| {
                            d.child(
                                div()
                                    .text_size(rems(9. / 16.))
                                    .text_color(ui::muted())
                                    .child(language::text(
                                        cx,
                                        "settings.appearance.layout.preview_workspace",
                                    )),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_0p5()
                        .overflow_hidden()
                        .when(profile.title_utilities, |d| {
                            d.child(preview_icon(IconName::Layers))
                        })
                        .children(preview_shortcuts(profile, ToolPlacement::Title, 4))
                        .when(profile.original_controls, |d| {
                            d.child(preview_icon(IconName::PanelLeft))
                        })
                        .child(preview_icon(IconName::Command))
                        .when(profile.original_controls, |d| {
                            d.child(preview_icon(IconName::Settings))
                                .child(preview_icon(IconName::PanelRight))
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .gap_1()
                .p_1()
                .when(has_left, |d| {
                    d.child(preview_rail(profile, ToolPlacement::Left))
                })
                .when(navigation, |d| {
                    d.child(
                        v_flex()
                            .flex_none()
                            .w(if profile.workspace_visible {
                                relative(0.24)
                            } else {
                                relative(0.10)
                            })
                            .min_w_0()
                            .gap_1()
                            .p_1()
                            .rounded_md()
                            .bg(ui::surface())
                            .when(profile.workspace_visible, |d| {
                                d.child(
                                    div()
                                        .text_size(rems(8. / 16.))
                                        .text_color(ui::faint())
                                        .truncate()
                                        .child(language::text(
                                            cx,
                                            "settings.appearance.layout.preview_workspaces",
                                        )),
                                )
                            })
                            .children((0..4).map(|index| {
                                h_flex()
                                    .h(rems(13. / 16.))
                                    .gap_1()
                                    .rounded_sm()
                                    .when(index == 0, |d| d.bg(ui::accent().opacity(0.16)))
                                    .child(preview_icon(if vertical {
                                        IconName::Bot
                                    } else {
                                        IconName::Layers
                                    }))
                                    .when(profile.workspace_visible, |d| {
                                        d.child(preview_line(0.50))
                                    })
                            })),
                    )
                })
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .p_1()
                        .rounded_md()
                        .bg(ui::panel())
                        .child(
                            h_flex()
                                .gap_1()
                                .child(preview_icon(IconName::Bot))
                                .child(preview_line(0.40)),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .p_1()
                                .rounded_md()
                                .bg(ui::surface())
                                .child(preview_line(0.86))
                                .child(preview_line(0.64))
                                .child(preview_line(0.76)),
                        )
                        .child(preview_line(0.72))
                        .child(div().flex_1())
                        .child(
                            h_flex()
                                .h(rems(23. / 16.))
                                .gap_1()
                                .px_1()
                                .rounded_md()
                                .border_1()
                                .border_color(ui::border())
                                .bg(ui::surface())
                                .child(div().flex_1().min_w_0().child(preview_line(0.64)))
                                .child(div().size(rems(9. / 16.)).rounded_full().bg(ui::accent())),
                        ),
                )
                .when(profile.sidebar_visible, |d| {
                    d.child(
                        v_flex()
                            .w(relative(0.28))
                            .flex_none()
                            .min_w_0()
                            .p_1()
                            .gap_1()
                            .rounded_md()
                            .bg(ui::surface())
                            .child(
                                h_flex()
                                    .gap_0p5()
                                    .child(preview_icon(profile.dock.icon()))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(rems(8. / 16.))
                                            .text_color(ui::muted())
                                            .child(language::text(cx, profile.dock.label_key())),
                                    ),
                            )
                            .when(
                                profile.original_controls
                                    && matches!(profile.dock, LayoutTool::Files | LayoutTool::Git),
                                |d| {
                                    d.child(
                                        h_flex()
                                            .gap_0p5()
                                            .child(preview_icon(IconName::Files))
                                            .child(preview_icon(IconName::Diff))
                                            .child(preview_icon(IconName::GitBranch)),
                                    )
                                },
                            )
                            .children((0..4).map(|index| {
                                h_flex()
                                    .gap_0p5()
                                    .child(preview_icon(if index == 0 {
                                        IconName::Folder
                                    } else {
                                        IconName::Files
                                    }))
                                    .child(preview_line(0.45))
                            })),
                    )
                })
                .when(has_right, |d| {
                    d.child(preview_rail(profile, ToolPlacement::Right))
                }),
        )
}

fn preset_card(
    preset: LayoutPreset,
    profile: &LayoutProfile,
    selected: bool,
    cx: &mut Context<SettingsView>,
) -> Stateful<Div> {
    let description = language::text(
        cx,
        match preset {
            LayoutPreset::Minimal => "settings.appearance.layout.preset_minimal",
            LayoutPreset::Expanded => "settings.appearance.layout.preset_expanded",
        },
    );
    let default_chip = language::text(cx, "settings.appearance.layout.default");
    div()
        .id(("layout-preset-card", preset as usize))
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1p5()
        .p_1p5()
        .rounded_xl()
        .border_2()
        .border_color(if selected { ui::accent() } else { ui::border() })
        .when(selected, |d| d.bg(ui::accent().opacity(0.08)))
        .cursor_pointer()
        .hover(|d| d.bg(ui::surface_hover()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.edit_presentation(|p| p.active = preset, cx);
        }))
        .child(layout_preview(profile, PRESET_PREVIEW, cx))
        .child(
            h_flex()
                .px_1()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui::fg())
                        .child(language::text(cx, preset.label_key())),
                )
                .when(preset == LayoutPreset::Expanded, |d| {
                    d.child(ui::chip(default_chip, ui::muted()))
                })
                .when(selected, |d| {
                    d.child(Icon::new(IconName::Check).xsmall().text_color(ui::accent()))
                }),
        )
        .child(
            div()
                .px_1()
                .text_xs()
                .text_color(ui::muted())
                .child(description),
        )
}

/// Tabs: one presentation, horizontal or vertical. Switching orientation
/// resets the navigator to the orientation's own (expanded when vertical).
fn choose_tabs(p: &mut LayoutProfile, layout: TabLayout) {
    if p.tab_layout != layout {
        p.tab_layout = layout;
        p.workspace_visible = layout == TabLayout::Vertical;
    }
    p.tabs_visible = true;
    p.tabs_sidebar_hidden = false;
}

/// The tabs choices, in the order of their labels.
const TAB_LAYOUTS: [TabLayout; 2] = [TabLayout::Horizontal, TabLayout::Vertical];

fn visibility_row(
    id: &'static str,
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    visible: bool,
    set: impl Fn(&mut LayoutProfile, bool) + 'static,
    cx: &mut Context<SettingsView>,
) -> Div {
    setting(
        label,
        Some(hint.into()),
        switch(
            id,
            visible,
            cx.listener(move |this, on: &bool, _, cx| {
                this.edit_presentation(|p| set(p.current_mut(), *on), cx);
            }),
        ),
    )
}

impl SettingsView {
    pub(crate) fn sync_presentation(&mut self, profiles: LayoutProfiles, cx: &mut Context<Self>) {
        self.layout_profiles = profiles;
        cx.notify();
    }

    fn edit_presentation(
        &mut self,
        edit: impl FnOnce(&mut LayoutProfiles),
        cx: &mut Context<Self>,
    ) {
        edit(&mut self.layout_profiles);
        self.layout_profiles.normalize();
        cx.emit(SettingsEvent::PresentationChanged(
            self.layout_profiles.clone(),
        ));
        cx.notify();
    }

    /// Workspace: the layout presets and the window's layout (tabs, the
    /// navigator, the right panel, the title bar's utilities and controls).
    pub(super) fn layout_section(&self, cx: &mut Context<Self>) -> Div {
        let profile = self.layout_profiles.current();
        let active = self.layout_profiles.active;
        let tab_index = usize::from(profile.vertical_tabs());
        let tabs = vec![
            language::text(cx, "settings.appearance.layout.choice_horizontal"),
            language::text(cx, "settings.appearance.layout.choice_vertical"),
        ];
        let navigator = vec![
            language::text(cx, "settings.appearance.layout.choice_expanded"),
            language::text(cx, "settings.appearance.layout.choice_icon_rail"),
        ];
        let tabs_title = language::text(cx, "settings.appearance.layout.tabs");
        let tabs_hint: SharedString =
            language::text(cx, "settings.appearance.layout.tabs_hint").into();
        let columns = Grid::PAIR.columns(self.preview_fit());

        section_described(
            IconName::PanelLeft,
            language::text(cx, "settings.appearance.layout.section"),
            language::text(cx, "settings.appearance.layout.description"),
        )
        .gap_2()
        .child(
            div()
                .grid()
                .grid_cols(2)
                .gap_2()
                .children(LayoutPreset::ALL.into_iter().map(|preset| {
                    preset_card(
                        preset,
                        self.layout_profiles.profile(preset),
                        active == preset,
                        cx,
                    )
                })),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(format!(
                            "{} {} · {}",
                            language::text(cx, "settings.appearance.layout.editing"),
                            language::text(cx, active.label_key()),
                            language::text(cx, "settings.appearance.layout.autosaved"),
                        )),
                )
                .child(
                    ActionButton::new("layout-reset-preset")
                        .secondary()
                        .xsmall()
                        .icon(Icon::new(IconName::RefreshCw))
                        .label(language::text(
                            cx,
                            "settings.appearance.layout.reset_preset",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edit_presentation(LayoutProfiles::reset, cx);
                        })),
                ),
        )
        .child(div().pt_2().child(ui::section_label(language::text(
            cx,
            "settings.appearance.layout.window_section",
        ))))
        .child(match columns {
            Some(columns) => stacked(
                tabs_title,
                Some(tabs_hint),
                self.choice_grid(
                    Group::Tabs,
                    columns,
                    TAB_LAYOUTS
                        .into_iter()
                        .zip(tabs)
                        .map(|(layout, label)| {
                            let mut preview = profile.clone();
                            choose_tabs(&mut preview, layout);
                            Choice {
                                label: label.into(),
                                thumb: layout_preview(&preview, CHOICE_PREVIEW, cx)
                                    .into_any_element(),
                                trailing: None,
                            }
                        })
                        .collect(),
                    Some(tab_index),
                    |index, this, cx| {
                        this.edit_presentation(
                            |p| choose_tabs(p.current_mut(), TAB_LAYOUTS[index]),
                            cx,
                        );
                    },
                    cx,
                ),
            ),
            None => setting(
                tabs_title,
                Some(tabs_hint),
                ui::segmented(
                    "layout-tabs",
                    &tabs,
                    Some(tab_index),
                    cx.listener(|this, index: &usize, _, cx| {
                        this.edit_presentation(
                            |p| choose_tabs(p.current_mut(), TAB_LAYOUTS[*index]),
                            cx,
                        );
                    }),
                ),
            ),
        })
        .when(profile.vertical_tabs(), |d| {
            let title = language::text(cx, "settings.appearance.layout.navigator_style");
            let selected = usize::from(profile.navigation_compact());
            d.child(match columns {
                Some(columns) => stacked(
                    title,
                    None,
                    self.choice_grid(
                        Group::Navigator,
                        columns,
                        navigator
                            .into_iter()
                            .enumerate()
                            .map(|(index, label)| {
                                let mut preview = profile.clone();
                                preview.workspace_visible = index == 0;
                                Choice {
                                    label: label.into(),
                                    thumb: layout_preview(&preview, CHOICE_PREVIEW, cx)
                                        .into_any_element(),
                                    trailing: None,
                                }
                            })
                            .collect(),
                        Some(selected),
                        |index, this, cx| {
                            this.edit_presentation(
                                |p| p.current_mut().workspace_visible = index == 0,
                                cx,
                            );
                        },
                        cx,
                    ),
                ),
                None => control(
                    title,
                    false,
                    ui::segmented(
                        "layout-navigator-style",
                        &navigator,
                        Some(selected),
                        cx.listener(|this, index: &usize, _, cx| {
                            this.edit_presentation(
                                |p| p.current_mut().workspace_visible = *index == 0,
                                cx,
                            );
                        }),
                    ),
                ),
            })
        })
        .child(visibility_row(
            "layout-right-panel",
            language::text(cx, "settings.appearance.layout.right_panel"),
            language::text(cx, "settings.appearance.layout.right_panel_hint"),
            profile.sidebar_visible,
            |p, visible| p.sidebar_visible = visible,
            cx,
        ))
        .child(visibility_row(
            "layout-title-utilities",
            language::text(cx, "settings.appearance.layout.title_utilities"),
            language::text(cx, "settings.appearance.layout.title_utilities_hint"),
            profile.title_utilities,
            |p, visible| p.title_utilities = visible,
            cx,
        ))
        .child(visibility_row(
            "layout-original-controls",
            language::text(cx, "settings.appearance.layout.original_controls"),
            language::text(cx, "settings.appearance.layout.original_controls_hint"),
            profile.original_controls,
            |p, visible| p.original_controls = visible,
            cx,
        ))
    }

    /// Tool placement: where each of the workspace's tools sits (title bar,
    /// left or right rail, or only in Commands), and their order.
    pub(super) fn tool_placement_section(&self, cx: &mut Context<Self>) -> Div {
        let profile = self.layout_profiles.current();
        let active = self.layout_profiles.active;
        let mut settings = section_described(
            IconName::Command,
            language::text(cx, "settings.appearance.layout.tool_placement"),
            language::text(cx, "settings.appearance.layout.tool_placement_hint"),
        )
        .gap_2();

        // The four destinations are also drop targets. This makes it possible
        // to move a tool into an entirely empty rail without leaving settings.
        // Where they fit, each is a miniature of the window with its place lit.
        let columns = Grid::QUAD.columns(self.preview_fit());
        let destinations = div()
            .grid()
            .grid_cols(columns.unwrap_or(4) as u16)
            .gap_1()
            .children(ToolPlacement::ALL.into_iter().map(|placement| {
                let tools: Vec<LayoutTool> = profile
                    .shortcuts
                    .iter()
                    .filter(|s| {
                        s.placement == placement
                            && !(active == LayoutPreset::Expanded && s.tool == LayoutTool::History)
                    })
                    .map(|s| s.tool)
                    .collect();
                let count = tools.len();
                v_flex()
                    .id(("layout-destination", placement as usize))
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .p_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(ui::border())
                    .bg(ui::well())
                    .drag_over::<LayoutDrag>(|style, _, _, _| style.bg(ui::accent().opacity(0.16)))
                    .on_drop(cx.listener(move |this, drag: &LayoutDrag, _, cx| {
                        this.edit_presentation(|p| p.current_mut().place(drag.0, placement), cx);
                    }))
                    .child(match columns {
                        Some(_) => placement_preview(placement, &tools).into_any_element(),
                        None => Icon::new(placement_icon(placement))
                            .small()
                            .text_color(ui::accent())
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_xs()
                            .child(language::text(cx, placement.label_key())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(format!("{count}")),
                    )
            }));
        settings = settings
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(destinations)
                    // Full card width: measures it for the page's miniatures.
                    .child(self.measure_previews(cx)),
            )
            .when(columns.is_none(), |d| d.child(widen_note(cx)));

        let mut rows = v_flex().gap_0p5();
        for shortcut in &profile.shortcuts {
            let tool = shortcut.tool;
            if active == LayoutPreset::Expanded && tool == LayoutTool::History {
                continue;
            }
            let selected = shortcut.placement;
            rows = rows.child(
                h_flex()
                    .id(("layout-tool-row", tool as usize))
                    .min_w_0()
                    .gap_2()
                    .py_1p5()
                    .px_1()
                    .rounded_md()
                    .border_b_1()
                    .border_color(ui::border().opacity(0.5))
                    .on_drag(LayoutDrag(tool), |drag, _, _, cx| {
                        let label = language::text(cx, drag.0.label_key());
                        cx.new(|_| DragLabel(label.into()))
                    })
                    .drag_over::<LayoutDrag>(|style, _, _, _| style.bg(ui::petal().opacity(0.18)))
                    .on_drop(cx.listener(move |this, drag: &LayoutDrag, _, cx| {
                        this.edit_presentation(|p| p.current_mut().move_before(drag.0, tool), cx);
                    }))
                    .child(
                        Icon::new(IconName::GripHorizontal)
                            .xsmall()
                            .text_color(ui::faint()),
                    )
                    .child(Icon::new(tool.icon()).small().text_color(ui::muted()))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .truncate()
                                    .child(language::text(cx, tool.label_key())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(ui::muted())
                                    .truncate()
                                    .child(language::text(cx, selected.label_key())),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_0p5()
                            .p_1()
                            .rounded_lg()
                            .bg(ui::well())
                            .children(ToolPlacement::ALL.into_iter().map(|placement| {
                                ActionButton::new((
                                    "layout-placement",
                                    (tool as usize) * 4 + placement as usize,
                                ))
                                .ghost()
                                .xsmall()
                                .selected(selected == placement)
                                .icon(Icon::new(placement_icon(placement)))
                                .tooltip(language::text(cx, placement.label_key()))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.edit_presentation(
                                            |p| p.current_mut().place(tool, placement),
                                            cx,
                                        );
                                    },
                                ))
                            })),
                    ),
            );
        }
        settings
            .when(active == LayoutPreset::Expanded, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "settings.appearance.layout.git_history")),
                )
            })
            .child(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::choose_tabs;
    use crate::features::workspaces::{LayoutPreset, LayoutProfile, TabLayout};

    #[test]
    fn choosing_tabs_resets_the_navigator_only_when_the_orientation_changes() {
        let mut profile = LayoutProfile::preset(LayoutPreset::Expanded);
        profile.tab_layout = TabLayout::Vertical;
        profile.workspace_visible = false; // the icon rail
        profile.tabs_visible = false;
        profile.tabs_sidebar_hidden = true;

        choose_tabs(&mut profile, TabLayout::Vertical);
        assert!(
            !profile.workspace_visible,
            "same orientation keeps the rail"
        );
        assert!(profile.tabs_visible && !profile.tabs_sidebar_hidden);

        choose_tabs(&mut profile, TabLayout::Horizontal);
        assert_eq!(profile.tab_layout, TabLayout::Horizontal);
        assert!(!profile.workspace_visible);

        choose_tabs(&mut profile, TabLayout::Vertical);
        assert_eq!(profile.tab_layout, TabLayout::Vertical);
        assert!(profile.workspace_visible, "vertical starts expanded");
    }
}
