//! The memory screen: observation list, detail pane, search and scope.

use crate::shared::button::ActionButton;
use gentle_core::engram::{SectionKind, parse_sections};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{MemoryEvent, MemoryScope, MemoryView, PickMachine};
use crate::shared::language;
use crate::shared::ui;

fn kind_color(kind: &str) -> Hsla {
    match kind.trim().to_ascii_lowercase().as_str() {
        "bugfix" | "bug" => ui::danger(),
        "decision" => ui::purple(),
        "architecture" => ui::info(),
        "discovery" | "learning" => ui::teal(),
        "pattern" => ui::success(),
        "config" | "preference" => ui::warning(),
        "session_summary" | "summary" => ui::champagne(),
        _ => ui::petal(),
    }
}

fn section_color(kind: SectionKind) -> Hsla {
    match kind {
        SectionKind::What => ui::info(),
        SectionKind::Why => ui::purple(),
        SectionKind::Where => ui::teal(),
        SectionKind::Learned => ui::success(),
    }
}

impl MemoryView {
    /// What the docked panel's machine picker offers: this computer, then
    /// each other machine in the list whose server reads its Engram, as its
    /// key (`None`: this computer), its name and whether it is the one read
    /// (none while the panel says why it reads nothing); nothing when no
    /// other machine reads its Engram, or for the screen.
    pub(crate) fn machine_choices(&self, cx: &App) -> Vec<(Option<String>, String, bool)> {
        let machines = crate::features::remote::engram_machines(cx);
        if !self.docked || machines.is_empty() {
            return Vec::new();
        }
        let shown = self.unavailable.is_none();
        let here = language::text(cx, "memory.machines.this_computer");
        std::iter::once((None, here, shown && !self.folder.is_remote()))
            .chain(machines.into_iter().map(|machine| {
                let current = shown
                    && self
                        .folder
                        .machine()
                        .is_some_and(|there| there.is(&machine.runner));
                (Some(machine.fingerprint), machine.name, current)
            }))
            .collect()
    }

    /// The machine picker: an icon whose tooltip names the machine read
    /// (docked at 320 px a name beside it would push Close out, and the
    /// menu's wrapper keeps the button from shrinking); its menu marks it.
    /// Choosing another tells the workspace, which decides the folder there.
    fn machine_picker(
        &self,
        choices: Vec<(Option<String>, String, bool)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let shown = choices
            .iter()
            .find(|(_, _, current)| *current)
            .map(|(_, name, _)| name.clone());
        ActionButton::new("memory-machines")
            .debug_selector(|| "memory-machines".into())
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::Monitor))
            .tooltip(shown.unwrap_or_else(|| language::text(cx, "memory.machines")))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                choices.iter().fold(menu, |menu, (machine, name, current)| {
                    let weak = weak.clone();
                    let machine = machine.clone();
                    menu.item(PopupMenuItem::new(name.clone()).checked(*current).on_click(
                        move |_, _, cx| {
                            let picked = PickMachine(machine.clone());
                            let _ = weak.update(cx, |_, cx| cx.emit(picked));
                        },
                    ))
                })
            })
    }

    /// The menu of the machine's Engram projects, each with its memory
    /// count; choosing one shows its memories.
    fn project_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let projects = self.projects.clone();
        let picked = match &self.scope {
            MemoryScope::Project(name) => Some(name.clone()),
            _ => None,
        };
        ActionButton::new("memory-projects")
            .debug_selector(|| "memory-projects".into())
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::Folder))
            .tooltip(language::text(cx, "memory.projects"))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, window, _| {
                projects.iter().fold(
                    menu.max_h(rems(380. / 16.).to_pixels(window.rem_size()))
                        .scrollable(true),
                    |menu, project| {
                        let weak = weak.clone();
                        let (name, memories) = (project.name.clone(), project.memories);
                        let label = name.clone();
                        menu.item(
                            PopupMenuItem::element(move |_, _| {
                                h_flex()
                                    .w_full()
                                    .gap_3()
                                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(ui::faint())
                                            .child(memories.to_string()),
                                    )
                            })
                            .checked(picked.as_deref() == Some(name.as_str()))
                            .on_click(move |_, _, cx| {
                                let scope = MemoryScope::Project(name.clone());
                                let _ = weak.update(cx, |this, cx| this.choose(scope, cx));
                            }),
                        )
                    },
                )
            })
    }
}

impl Render for MemoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let machines = self.machine_choices(cx);
        if let Some(reason) = self.unavailable.clone() {
            // The picker stays, so another machine's Engram can be read.
            return v_flex()
                .size_full()
                .min_h_0()
                .p_4()
                .gap_2()
                .text_xs()
                .text_color(ui::muted())
                .when(!machines.is_empty(), |d| {
                    d.child(h_flex().min_w_0().child(self.machine_picker(machines, cx)))
                })
                .child(Icon::new(IconName::Monitor).small())
                .child(reason)
                .into_any_element();
        }
        let selected = self
            .selected
            .and_then(|id| self.items.iter().find(|o| o.id == id))
            .cloned();
        // The rows are the scroll area's own children, so `list_scroll` can
        // bring the memory the screen opened on into view.
        let rows: Vec<AnyElement> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let id = o.id;
                let active = self.selected == Some(id);
                let row = v_flex()
                    .id(("memory", id as u64))
                    .px_3()
                    .py_2()
                    .gap_1()
                    .rounded_lg()
                    .cursor_pointer()
                    .border_1()
                    .border_color(transparent_black())
                    .when(active, |d| {
                        d.bg(ui::raised()).border_color(ui::border_strong())
                    })
                    .when(!active, |d| d.hover(|d| d.bg(ui::surface_hover())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id);
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(ui::chip(o.kind.clone(), kind_color(&o.kind)).flex_shrink_0())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(ui::fg())
                                    .child(o.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(ui::faint())
                            .child(format!(
                                "{}{}",
                                o.updated_at
                                    .get(..16)
                                    .unwrap_or(&o.updated_at)
                                    .replace('T', " "),
                                o.project
                                    .as_ref()
                                    .filter(|_| self.scope == MemoryScope::AllProjects)
                                    .map(|p| format!(" · {p}"))
                                    .unwrap_or_default()
                            )),
                    );
                ui::appear(("memory-row", i), div().child(row)).into_any_element()
            })
            .collect();

        let body: AnyElement = if let Some(error) = &self.error {
            div()
                .p_4()
                .child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(ui::danger().opacity(0.08))
                        .border_1()
                        .border_color(ui::danger().opacity(0.22))
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .small()
                                .text_color(ui::danger())
                                .mt_0p5(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .text_color(ui::danger())
                                .child(error.clone()),
                        ),
                )
                .into_any_element()
        } else if self.items.is_empty() && !self.loading {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .p_8()
                .child(Icon::new(IconName::Brain).text_color(ui::faint()))
                .child(
                    div()
                        .max_w(rems(420. / 16.))
                        .text_center()
                        .text_sm()
                        .text_color(ui::muted())
                        .child(if self.listed.is_empty() {
                            language::text(cx, "memory.empty.nothing")
                        } else {
                            language::text(cx, "memory.empty.no_match")
                        }),
                )
                .into_any_element()
        } else {
            let layout = if self.docked { v_flex() } else { h_flex() };
            layout
                .size_full()
                .min_h_0()
                .items_start()
                .child(
                    div()
                        .relative()
                        .when(self.docked, |d| d.w_full().h(relative(0.4)).min_h_0())
                        .when(!self.docked, |d| {
                            d.w(relative(0.4))
                                .min_w(rems(220. / 16.))
                                .max_w(rems(340. / 16.))
                                .h_full()
                        })
                        .flex_shrink_0()
                        .child(
                            div()
                                .id("memory-list")
                                .debug_selector(|| "memory-list".into())
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.list_scroll)
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .p_2()
                                .children(rows)
                                .when(self.more, |d| {
                                    d.child(
                                        h_flex().pt_1().child(
                                            ActionButton::new("memory-more")
                                                .small()
                                                .ghost()
                                                .icon(Icon::new(IconName::ChevronDown))
                                                .label(language::text(cx, "memory.load_more"))
                                                .loading(self.loading)
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| {
                                                        this.load_more(cx)
                                                    }),
                                                ),
                                        ),
                                    )
                                }),
                        )
                        .vertical_scrollbar(&self.list_scroll),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .when(self.docked, |d| d.w_full().border_t_1())
                        .when(!self.docked, |d| d.h_full().border_l_1())
                        .border_color(ui::border())
                        .child(
                            v_flex()
                                .id("memory-detail")
                                .debug_selector(|| "memory-detail".into())
                                .size_full()
                                .when(self.docked, |d| d.p_3())
                                .when(!self.docked, |d| d.p_5())
                                .overflow_y_scroll()
                                .track_scroll(&self.detail_scroll)
                                .gap_3()
                                .when_some(selected, |d, o| {
                                    d.child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ui::fg())
                                            .child(o.title.clone()),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(ui::chip(format!("#{}", o.id), ui::faint()))
                                            .child(ui::chip(o.kind.clone(), kind_color(&o.kind)))
                                            .when(!o.scope.is_empty(), |d| {
                                                d.child(ui::chip(o.scope.clone(), ui::petal()))
                                            })
                                            .when_some(o.topic_key.clone(), |d, k| {
                                                d.child(ui::chip(k, ui::champagne()))
                                            })
                                            .when(o.revision_count > 0, |d| {
                                                d.child(ui::chip(
                                                    format!(
                                                        "{} {}",
                                                        o.revision_count,
                                                        language::text(cx, "memory.revisions")
                                                    ),
                                                    ui::muted(),
                                                ))
                                            }),
                                    )
                                    .child(
                                        if let Some(sections) = parse_sections(&o.content) {
                                            ui::card()
                                                .p_4()
                                                .gap_4()
                                                .children(sections.into_iter().enumerate().map(
                                                    |(idx, section)| {
                                                        let color = section_color(section.kind);
                                                        v_flex()
                                                    .gap_1p5()
                                                    .child(h_flex().child(ui::chip(
                                                        language::text(
                                                            cx,
                                                            section.kind.label_key(),
                                                        ),
                                                        color,
                                                    )))
                                                    .child(
                                                        div().text_sm().text_color(ui::fg()).child(
                                                            TextView::markdown(
                                                                SharedString::from(format!(
                                                                    "memory-sec-{}-{}",
                                                                    o.id, idx
                                                                )),
                                                                section.body,
                                                            )
                                                            .selectable(true)
                                                            .style(ui::prose_style())
                                                            .list_style(ui::prose_list_style()),
                                                        ),
                                                    )
                                                    },
                                                ))
                                                .into_any_element()
                                        } else {
                                            ui::card()
                                                .p_4()
                                                .child(
                                                    div().text_sm().text_color(ui::fg()).child(
                                                        TextView::markdown(
                                                            SharedString::from(format!(
                                                                "memory-body-{}",
                                                                o.id
                                                            )),
                                                            o.content.clone(),
                                                        )
                                                        .selectable(true)
                                                        .style(ui::prose_style())
                                                        .list_style(ui::prose_list_style()),
                                                    ),
                                                )
                                                .into_any_element()
                                        },
                                    )
                                }),
                        )
                        .vertical_scrollbar(&self.detail_scroll),
                )
                .into_any_element()
        };

        let (backdrop, panel) = ui::workspace_screen(None);
        let panel = if self.docked {
            v_flex().size_full().min_h_0()
        } else {
            panel.max_w(rems(1100. / 16.))
        };
        let panel = panel
            .child(
                ui::screen_header()
                    .child(Icon::new(IconName::Brain).small().text_color(ui::muted()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::fg())
                            .child(language::text(cx, "memory.title")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(self.header(cx)),
                    )
                    // Here rather than on the scope's row, which has no
                    // room for it docked: the header's text yields instead.
                    .when(!machines.is_empty(), |d| {
                        d.child(self.machine_picker(machines, cx))
                    })
                    .when(!self.projects.is_empty(), |d| {
                        d.child(self.project_picker(cx))
                    })
                    .when(self.loading, |d| {
                        d.child(Spinner::new().small().color(ui::accent()))
                    })
                    .child(
                        ActionButton::new("memory-close")
                            .debug_selector(|| "memory-close".into())
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(MemoryEvent::Close))),
                    ),
            )
            .child(
                (if self.docked { v_flex() } else { h_flex() })
                    .flex_none()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(ui::border())
                    .child(
                        ui::field()
                            .flex_1()
                            .min_w_0()
                            .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                            .child(Input::new(&self.query).appearance(false).small()),
                    )
                    // Scope and reload share a row: docked, under the search,
                    // the reload takes the row's free end instead of a row
                    // of its own.
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .justify_between()
                            .child({
                                let scope = vec![
                                    language::text(cx, "memory.scope.this_project"),
                                    language::text(cx, "memory.scope.all_projects"),
                                ];
                                // A project picked in the menu is neither.
                                let selected = match self.scope {
                                    MemoryScope::ThisProject => Some(0),
                                    MemoryScope::AllProjects => Some(1),
                                    MemoryScope::Project(_) => None,
                                };
                                ui::segmented(
                                    "memory-scope",
                                    &scope,
                                    selected,
                                    cx.listener(|this, index: &usize, _, cx| {
                                        this.choose(
                                            if *index == 1 {
                                                MemoryScope::AllProjects
                                            } else {
                                                MemoryScope::ThisProject
                                            },
                                            cx,
                                        )
                                    }),
                                )
                                .debug_selector(|| "memory-scope".into())
                            })
                            .child(
                                ActionButton::new("memory-refresh")
                                    .debug_selector(|| "memory-refresh".into())
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::RefreshCw))
                                    .tooltip(language::text(cx, "memory.reload"))
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body));
        if self.docked {
            panel.into_any_element()
        } else {
            backdrop
                .occlude()
                .child(ui::pop_in("memory-screen", panel))
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use gentle_core::engram::{MemoryTarget, Observation};
    use gpui_kit::component::Theme;
    use gpui_kit::component::scroll::ScrollbarMode;
    use gpui_kit::{
        AppContext as _, Bounds, Context, Entity, IntoElement, Modifiers, MouseButton,
        ParentElement as _, Pixels, Point, Render, Styled as _, TestAppContext, VisualTestContext,
        Window, div, point, px,
    };

    use super::MemoryView;

    /// The memory screen at a fixed size, so its layout doesn't depend on
    /// the test display.
    struct Host(Entity<MemoryView>, Pixels);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.1).h(px(700.)).child(self.0.clone())
        }
    }

    fn observation(id: i64) -> Observation {
        Observation {
            id,
            kind: "decision".into(),
            title: format!("Memory {id}"),
            content: (0..120).map(|line| format!("Line {line}\n\n")).collect(),
            project: Some("shop".into()),
            scope: "project".into(),
            topic_key: None,
            revision_count: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// The screen showing 40 long memories, without asking Engram: the load
    /// `new` starts is dropped before it runs.
    fn open(
        cx: &mut TestAppContext,
        docked: bool,
        width: f32,
    ) -> (Entity<MemoryView>, &mut VisualTestContext) {
        let (host, cx) = cx.add_window_view(|window, cx| {
            let memory = cx.new(|cx| {
                let cwd = crate::features::backend::Folder::here(std::env::temp_dir());
                let mut view = if docked {
                    MemoryView::new_docked(cwd, window, cx)
                } else {
                    MemoryView::new(cwd, MemoryTarget::default(), window, cx)
                };
                view.without_engram();
                view.items = (1..=40).map(observation).collect();
                view.selected = Some(1);
                view
            });
            Host(memory, px(width))
        });
        let memory = host.read_with(cx, |host, _| host.0.clone());
        draw(cx);
        (memory, cx)
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| Theme::set_scrollbar_mode(ScrollbarMode::Always, cx));
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
    }

    fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        cx.debug_bounds(selector).expect(selector)
    }

    /// A press near the bottom of the pane's right edge, where its
    /// scrollbar's track runs.
    fn press_track(cx: &mut VisualTestContext, pane: Bounds<Pixels>) {
        let at: Point<Pixels> = point(pane.right() - px(6.), pane.bottom() - px(8.));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        draw(cx);
    }

    /// S10: the list and the detail each show a scrollbar, so a press on
    /// its track scrolls that pane, and only that one.
    #[gpui_kit::test]
    fn list_and_detail_scroll_from_their_own_scrollbar(cx: &mut TestAppContext) {
        init(cx);
        for (docked, width) in [(true, 320.), (false, 1000.)] {
            let (memory, cx) = open(cx, docked, width);
            let offsets = |cx: &mut VisualTestContext| {
                memory.read_with(cx, |view, _| {
                    (view.list_scroll.offset().y, view.detail_scroll.offset().y)
                })
            };
            assert_eq!(offsets(cx), (px(0.), px(0.)), "docked: {docked}");

            let list = bounds(cx, "memory-list");
            press_track(cx, list);
            let (list_offset, detail_offset) = offsets(cx);
            assert!(list_offset < px(0.), "docked: {docked}: {list_offset:?}");
            assert_eq!(detail_offset, px(0.), "docked: {docked}");

            let detail = bounds(cx, "memory-detail");
            press_track(cx, detail);
            let (list_after, detail_offset) = offsets(cx);
            assert_eq!(list_after, list_offset, "docked: {docked}");
            assert!(
                detail_offset < px(0.),
                "docked: {docked}: {detail_offset:?}"
            );
        }
    }

    /// A machine whose relay answers each Engram read with what `answer`
    /// gives for it (an `engram_result`'s status and body, or an `error`'s
    /// message), and the reads it got.
    fn machine(
        answer: fn(&serde_json::Value) -> Result<serde_json::Value, &'static str>,
    ) -> (
        crate::features::remote::Runner,
        std::sync::mpsc::Receiver<serde_json::Value>,
    ) {
        use pi_rpc::remote::{Connection, Stream};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let ours = Connection::plain(Stream::Tcp(ours), "studio".into()).unwrap();
        let theirs = Connection::plain(Stream::Tcp(theirs), "app".into()).unwrap();
        let (heard, reads) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let incoming = theirs.incoming();
            while let Ok(message) = incoming.recv_blocking() {
                let id = message["id"].clone();
                let reply = match answer(&message["read"]) {
                    Ok(mut answered) => {
                        answered["type"] = "engram_result".into();
                        answered["id"] = id;
                        answered
                    }
                    Err(why) => serde_json::json!({"type": "error", "id": id, "message": why}),
                };
                let _ = heard.send(message["read"].clone());
                theirs.send(&reply).unwrap();
            }
        });
        (crate::features::remote::Runner::over("studio", ours), reads)
    }

    /// The screen reading `folder`, once its first load ended.
    fn loaded(
        cx: &mut TestAppContext,
        folder: crate::features::backend::Folder,
    ) -> (Entity<MemoryView>, &mut VisualTestContext) {
        let (host, cx) = cx.add_window_view(|window, cx| {
            let memory = cx.new(|cx| MemoryView::new(folder, MemoryTarget::default(), window, cx));
            Host(memory, px(1000.))
        });
        let memory = host.read_with(cx, |host, _| host.0.clone());
        for _ in 0..500 {
            draw(cx);
            if !memory.read_with(cx, |view, _| view.loading) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        (memory, cx)
    }

    /// Another machine's folder: Memory reads that machine's Engram through
    /// its relay, for the folder there, with the same reads as here.
    #[gpui_kit::test]
    fn a_folder_on_another_machine_reads_that_machines_engram(cx: &mut TestAppContext) {
        init(cx);
        let (studio, reads) = machine(|read| {
            Ok(match read["kind"].as_str() {
                Some("project") => serde_json::json!({"status": 200, "body": {"project": "shop"}}),
                _ => serde_json::json!({"status": 200, "body": [
                    {"id": 1, "title": "one", "type": "decision"},
                    {"id": 2, "title": "two", "type": "bugfix"},
                ]}),
            })
        });
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        memory.read_with(cx, |view, _| {
            assert_eq!(view.error, None);
            assert_eq!(view.project.as_deref(), Some("shop"));
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [1, 2]);
        });
        let reads: Vec<_> = reads
            .try_iter()
            .filter(|r| r["kind"] != "projects")
            .collect();
        assert_eq!(
            reads,
            [
                serde_json::json!({"kind": "project", "cwd": "/home/me/app"}),
                serde_json::json!({"kind": "recent", "project": "shop", "limit": 61}),
            ]
        );
    }

    /// Opened on a memory of another machine's project that the page
    /// doesn't hold, Memory reads it there by id; a search there reads that
    /// machine's matches, its text sent as it was typed.
    #[gpui_kit::test]
    fn another_machines_observation_and_search_read_there(cx: &mut TestAppContext) {
        init(cx);
        let (studio, reads) = machine(|read| {
            Ok(match read["kind"].as_str() {
                Some("observation") => serde_json::json!({"status": 200,
                    "body": {"id": 9, "title": "nine", "type": "decision"}}),
                Some("search") => serde_json::json!({"status": 200,
                    "body": [{"id": 3, "title": "three", "type": "bugfix"}]}),
                _ => serde_json::json!({"status": 200,
                    "body": [{"id": 1, "title": "one", "type": "decision"}]}),
            })
        });
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let target = MemoryTarget {
            project: Some("shop".into()),
            observation: Some(9),
        };
        let (host, cx) = cx.add_window_view(|window, cx| {
            let memory = cx.new(|cx| MemoryView::new(folder, target, window, cx));
            Host(memory, px(1000.))
        });
        let memory = host.read_with(cx, |host, _| host.0.clone());
        let settle = |cx: &mut VisualTestContext| {
            for _ in 0..500 {
                draw(cx);
                if !memory.read_with(cx, |view, _| view.loading) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        settle(cx);
        memory.read_with(cx, |view, _| {
            assert_eq!(view.error, None);
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [9, 1]);
            assert_eq!(view.selected, Some(9));
        });

        cx.update(|window, cx| {
            memory.update(cx, |view, cx| {
                view.query
                    .update(cx, |query, cx| query.set_value("a&b=c", window, cx));
                view.reload(cx);
            })
        });
        settle(cx);
        memory.read_with(cx, |view, _| {
            assert_eq!(view.error, None);
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [3]);
        });
        let reads: Vec<_> = reads
            .try_iter()
            .filter(|r| r["kind"] != "projects")
            .collect();
        assert_eq!(
            reads,
            [
                serde_json::json!({"kind": "recent", "project": "shop", "limit": 61}),
                serde_json::json!({"kind": "observation", "id": 9}),
                serde_json::json!({"kind": "search", "q": "a&b=c", "project": "shop",
                    "limit": 40}),
            ]
        );
    }

    /// What goes wrong on the other machine shows in the panel, naming it.
    #[gpui_kit::test]
    fn another_machines_engram_failing_shows_naming_the_machine(cx: &mut TestAppContext) {
        init(cx);
        let (studio, _) = machine(|_| Err("Engram is not running on this machine"));
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        memory.read_with(cx, |view, _| {
            assert_eq!(
                view.error.as_deref(),
                Some("studio: Engram is not running on this machine")
            );
            assert!(view.items.is_empty());
        });
    }

    /// Draw until `done` holds of the screen; it fails once about five
    /// seconds pass without it.
    fn until(
        cx: &mut VisualTestContext,
        memory: &Entity<MemoryView>,
        done: impl Fn(&MemoryView) -> bool,
    ) {
        for _ in 0..500 {
            draw(cx);
            if memory.read_with(cx, |view, _| !view.loading && done(view)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the Memory screen didn't reach the state waited for within 5 s");
    }

    /// What another machine's Engram answers in the project tests: `shop`
    /// for the folder, two projects, and each project's own memories.
    fn projects_machine(read: &serde_json::Value) -> Result<serde_json::Value, &'static str> {
        Ok(match (read["kind"].as_str(), read["project"].as_str()) {
            (Some("project"), _) => {
                serde_json::json!({"status": 200, "body": {"project": "shop"}})
            }
            (Some("projects"), _) => serde_json::json!({"status": 200, "body": {"count": 2,
                "projects": [{"name": "shop", "observation_count": 3},
                             {"name": "api", "observation_count": 9}]}}),
            (_, Some("api")) => serde_json::json!({"status": 200,
                "body": [{"id": 5, "title": "five", "type": "decision"}]}),
            _ => serde_json::json!({"status": 200,
                "body": [{"id": 1, "title": "one", "type": "decision"}]}),
        })
    }

    /// The project picker lists the machine's Engram projects, most
    /// memories first; choosing one shows that project's memories, and the
    /// header names it.
    #[gpui_kit::test]
    fn choosing_a_project_shows_its_memories(cx: &mut TestAppContext) {
        init(cx);
        let (studio, reads) = machine(projects_machine);
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        until(cx, &memory, |view| !view.projects.is_empty());
        memory.read_with(cx, |view, _| {
            let names: Vec<_> = view.projects.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["api", "shop"]);
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [1]);
        });
        assert!(cx.debug_bounds("memory-projects").is_some());
        let _: Vec<_> = reads.try_iter().collect();

        memory.update(cx, |view, cx| {
            view.choose(super::super::MemoryScope::Project("api".into()), cx)
        });
        until(cx, &memory, |view| {
            view.items.first().map(|o| o.id) == Some(5)
        });
        memory.read_with(cx, |view, cx| {
            assert_eq!(view.error, None);
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [5]);
            assert_eq!(view.header(cx), "Engram · api");
        });
        let reads: Vec<_> = reads.try_iter().collect();
        assert_eq!(
            reads,
            [serde_json::json!({"kind": "recent", "project": "api", "limit": 61})]
        );
    }

    /// A server or Engram that doesn't list projects hides the picker, and
    /// the memories still show.
    #[gpui_kit::test]
    fn the_project_picker_hides_when_projects_cant_be_listed(cx: &mut TestAppContext) {
        init(cx);
        static REFUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let (studio, _) = machine(|read| {
            if read["kind"] == "projects" && REFUSE.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("read must be one of project, recent, search or observation");
            }
            projects_machine(read)
        });
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        until(cx, &memory, |view| !view.projects.is_empty());
        assert!(cx.debug_bounds("memory-projects").is_some());

        REFUSE.store(true, std::sync::atomic::Ordering::SeqCst);
        memory.update(cx, |view, cx| view.refresh(cx));
        until(cx, &memory, |view| view.projects.is_empty());
        memory.read_with(cx, |view, _| {
            assert!(view.projects.is_empty());
            assert_eq!(view.error, None);
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [1]);
        });
        assert!(cx.debug_bounds("memory-projects").is_none());
    }

    /// "All projects" lists every project's memories even when Engram can't
    /// say which project the folder is (`/project/current` failing);
    /// "This project" still shows why.
    #[gpui_kit::test]
    fn all_projects_loads_when_the_folders_project_fails(cx: &mut TestAppContext) {
        init(cx);
        let (studio, reads) = machine(|read| {
            Ok(match read["kind"].as_str() {
                Some("project") => serde_json::json!({"status": 409, "body": {
                    "code": "project_transition_conflict", "error": "project in transition"}}),
                _ => serde_json::json!({"status": 200,
                    "body": [{"id": 1, "title": "one", "type": "decision"}]}),
            })
        });
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        memory.read_with(cx, |view, _| {
            assert_eq!(view.error.as_deref(), Some("studio: project in transition"));
        });
        let _: Vec<_> = reads.try_iter().collect();

        memory.update(cx, |view, cx| {
            view.choose(super::super::MemoryScope::AllProjects, cx)
        });
        until(cx, &memory, |view| view.error.is_none());
        memory.read_with(cx, |view, cx| {
            assert_eq!(view.error, None);
            let ids: Vec<_> = view.items.iter().map(|o| o.id).collect();
            assert_eq!(ids, [1]);
            assert_eq!(view.header(cx), "Engram · all projects");
        });
        let reads: Vec<_> = reads.try_iter().collect();
        assert_eq!(reads, [serde_json::json!({"kind": "recent", "limit": 61})]);
    }

    /// The project picker sits in the header, before Close, both in view
    /// docked at its narrowest and in the screen; the scope's row keeps
    /// Reload in view.
    #[gpui_kit::test]
    fn the_project_picker_fits_the_header(cx: &mut TestAppContext) {
        init(cx);
        for (docked, width) in [(true, 320.), (false, 1000.)] {
            let (memory, cx) = open(cx, docked, width);
            memory.update(cx, |view, cx| {
                view.project = Some("a-project-with-a-rather-long-name".into());
                view.projects = vec![gentle_core::engram::ProjectSummary {
                    name: "shop".into(),
                    memories: 3,
                }];
                cx.notify();
            });
            draw(cx);
            let scope = bounds(cx, "memory-scope");
            let picker = bounds(cx, "memory-projects");
            let close = bounds(cx, "memory-close");
            let refresh = bounds(cx, "memory-refresh");
            assert!(
                picker.bottom() <= scope.top(),
                "docked: {docked}: {picker:?}"
            );
            assert!(
                close.left() >= picker.right(),
                "docked: {docked}: {close:?}"
            );
            assert!(close.right() <= px(width), "docked: {docked}: {close:?}");
            assert!(
                refresh.right() <= px(width),
                "docked: {docked}: {refresh:?}"
            );
        }
    }

    /// Reload reads the project list again, not only the memories.
    #[gpui_kit::test]
    fn reload_reads_the_project_list_again(cx: &mut TestAppContext) {
        init(cx);
        let (studio, reads) = machine(projects_machine);
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        until(cx, &memory, |view| !view.projects.is_empty());
        let _: Vec<_> = reads.try_iter().collect();

        let reload = bounds(cx, "memory-refresh");
        cx.simulate_click(reload.center(), Modifiers::none());
        until(cx, &memory, |view| !view.projects.is_empty());
        let mut kinds: Vec<_> = std::iter::from_fn(|| {
            reads
                .recv_timeout(std::time::Duration::from_secs(5))
                .ok()
                .map(|read| read["kind"].as_str().unwrap_or_default().to_string())
        })
        .take(2)
        .collect();
        kinds.sort();
        assert_eq!(kinds, ["projects", "recent"]);
    }

    /// Read for another machine's folder with a project picked, Memory goes
    /// back to This project, lets go of the first machine's project list
    /// and reads the other's list, project and memories.
    #[gpui_kit::test]
    fn reading_for_another_folder_lets_the_picked_project_go(cx: &mut TestAppContext) {
        init(cx);
        let (studio, _) = machine(projects_machine);
        let (other, reads) = machine(|read| {
            Ok(match read["kind"].as_str() {
                Some("project") => serde_json::json!({"status": 200, "body": {"project": "box"}}),
                Some("projects") => serde_json::json!({"status": 200, "body": {"count": 1,
                    "projects": [{"name": "box", "observation_count": 4}]}}),
                _ => serde_json::json!({"status": 200,
                    "body": [{"id": 7, "title": "seven", "type": "decision"}]}),
            })
        });
        let folder = crate::features::backend::Folder::on(studio, "/home/me/app");
        let (memory, cx) = loaded(cx, folder);
        until(cx, &memory, |view| !view.projects.is_empty());
        memory.update(cx, |view, cx| {
            view.choose(super::super::MemoryScope::Project("api".into()), cx)
        });
        until(cx, &memory, |view| {
            view.items.first().map(|o| o.id) == Some(5)
        });

        let there = crate::features::backend::Folder::on(other, "/srv/box");
        memory.update(cx, |view, cx| {
            view.read_for(there.clone(), cx);
            assert_eq!(view.scope, super::super::MemoryScope::ThisProject);
            assert!(view.projects.is_empty(), "{:?}", view.projects);
        });
        until(cx, &memory, |view| {
            !view.projects.is_empty() && view.items.first().map(|o| o.id) == Some(7)
        });
        memory.read_with(cx, |view, _| {
            assert_eq!(view.folder, there);
            assert_eq!(view.project.as_deref(), Some("box"));
            let names: Vec<_> = view.projects.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["box"]);
        });
        let mut reads: Vec<_> = reads.try_iter().collect();
        reads.sort_by_key(|read| read["kind"].as_str().unwrap_or_default().to_string());
        assert_eq!(
            reads,
            [
                serde_json::json!({"kind": "project", "cwd": "/srv/box"}),
                serde_json::json!({"kind": "projects"}),
                serde_json::json!({"kind": "recent", "project": "box", "limit": 61}),
            ]
        );
    }

    /// Docked at its narrowest, with a machine whose name is long, the
    /// machine picker sits in the header before the project picker and
    /// Close stays in view, also while a read runs; the screen has none.
    #[gpui_kit::test]
    fn the_machine_picker_fits_the_header(cx: &mut TestAppContext) {
        use pi_rpc::remote::{Connection, Stream};
        init(cx);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_theirs, _) = listener.accept().unwrap();
        let ours = Connection::plain(Stream::Tcp(ours), "far".into()).unwrap();
        let scratch = std::env::temp_dir().join(format!(
            "gentle-memory-machines-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        cx.update(|cx| {
            crate::features::remote::load(
                Some(scratch.join("settings.json")),
                Some(scratch.join("remote")),
                false,
                cx,
            );
            crate::features::remote::serve_machine(
                crate::features::remote::SavedMachine {
                    name: "a-build-machine-with-a-rather-long-name".into(),
                    host: "127.0.0.1".into(),
                    port: 1,
                    fingerprint: "SHA256:far".into(),
                },
                ours,
                &serde_json::json!({"type": "hello", "version": 1, "engram": true}),
                vec![],
                cx,
            );
        });
        for (docked, width) in [(true, 320.), (false, 1000.)] {
            let (memory, cx) = open(cx, docked, width);
            memory.update(cx, |view, cx| {
                view.project = Some("a-project-with-a-rather-long-name".into());
                view.projects = vec![gentle_core::engram::ProjectSummary {
                    name: "shop".into(),
                    memories: 3,
                }];
                // The spinner too, as while a read runs.
                view.loading = true;
                cx.notify();
            });
            draw(cx);
            if !docked {
                assert!(cx.debug_bounds("memory-machines").is_none());
                continue;
            }
            let machines = bounds(cx, "memory-machines");
            let picker = bounds(cx, "memory-projects");
            let close = bounds(cx, "memory-close");
            let scope = bounds(cx, "memory-scope");
            assert!(machines.bottom() <= scope.top(), "{machines:?}");
            assert!(machines.right() <= picker.left(), "{machines:?} {picker:?}");
            assert!(close.left() >= picker.right(), "{close:?}");
            assert!(close.right() <= px(width), "{close:?}");
        }
    }

    /// S11: Reload sits on the scope's row, after it, both docked (under
    /// the search) and in the screen (beside the search).
    #[gpui_kit::test]
    fn reload_sits_on_the_scope_row(cx: &mut TestAppContext) {
        init(cx);
        for (docked, width) in [(true, 320.), (false, 1000.)] {
            let (_, cx) = open(cx, docked, width);
            let scope = bounds(cx, "memory-scope");
            let refresh = bounds(cx, "memory-refresh");
            let middle = refresh.center().y;
            assert!(
                scope.top() <= middle && middle <= scope.bottom(),
                "docked: {docked}: scope {scope:?}, refresh {refresh:?}"
            );
            assert!(
                refresh.left() >= scope.right(),
                "docked: {docked}: scope {scope:?}, refresh {refresh:?}"
            );
            assert!(refresh.right() <= px(width), "docked: {docked}");
        }
    }
}
