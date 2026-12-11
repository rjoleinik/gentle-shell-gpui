//! Appearance's Typography, Themes and Visual effects pages: the interface
//! size and fonts; the theme library (searched by name, filtered by kind)
//! and sharing themes (export one as a `.gentletheme` file, import one from
//! a file, a link or a drop); the person's own background (an image or a
//! video over any theme, picked or dropped); and the window's glass
//! (transparency, blur, opacity) with the theme's decorations, motion and
//! the panel edges.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::shared::button::ActionButton;
use gentle_core::appearance_preview::Grid;
use gentle_core::backdrop_layout::MAX_PARALLAX;
use gentle_core::input_style::InputStyle;
use gentle_core::interface_size;
use gentle_core::panel_borders::PanelBorders;
use gentle_core::theme_decorations::ThemeDecorations;
use gentle_core::typing_kisses::TypingKisses;
use gpui_kit::assets::IconName;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{Tone, note, section, setting, stacked, switch};
use super::miniatures;
use super::previews::{Choice, Group, widen_note, with_summary};
use crate::features::session::input_style;
use crate::platform::video::{self, VideoError};
use crate::shared::backdrop::custom::{self as custom_background, CustomBackground, MAX_DIM};
use crate::shared::backdrop::model::{Fit, VideoSource};
use crate::shared::backdrop::{self, SHARE_EXTENSION};
use crate::shared::{language, themes, ui};

/// A shared theme bigger than this isn't downloaded.
const MAX_DOWNLOAD: u64 = 32 << 20;

/// Which themes the library shows, by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ThemeFilter {
    #[default]
    All,
    Dark,
    Light,
    /// With a backdrop of its own: a sky, a picture or a scene.
    Animated,
}

impl ThemeFilter {
    const ALL: [Self; 4] = [Self::All, Self::Dark, Self::Light, Self::Animated];

    /// The kind a theme is shown as: animated first, then light or dark.
    fn of(theme: &themes::Theme) -> Self {
        if theme.background.is_some() {
            Self::Animated
        } else if theme.light {
            Self::Light
        } else {
            Self::Dark
        }
    }

    /// Whether the library shows `theme` under this filter. An animated
    /// theme is still dark or light.
    fn admits(self, theme: &themes::Theme) -> bool {
        match self {
            Self::All => true,
            Self::Dark => !theme.light,
            Self::Light => theme.light,
            Self::Animated => theme.background.is_some(),
        }
    }

    fn label_key(self) -> &'static str {
        match self {
            Self::All => "settings.appearance.themes.filter_all",
            Self::Dark => "settings.appearance.themes.filter_dark",
            Self::Light => "settings.appearance.themes.filter_light",
            Self::Animated => "settings.appearance.themes.filter_animated",
        }
    }
}

/// What each kiss choice is called, as the catalog key of its label.
fn kisses_key(choice: TypingKisses) -> &'static str {
    match choice {
        TypingKisses::Auto => "settings.appearance.theme.typing_kisses_auto",
        TypingKisses::Off => "settings.toggle.off",
    }
}

/// One line next to the kiss choice, as the catalog key of its summary.
fn kisses_summary_key(choice: TypingKisses) -> &'static str {
    match choice {
        TypingKisses::Auto => "settings.appearance.theme.typing_kisses_summary_auto",
        TypingKisses::Off => "settings.appearance.theme.typing_kisses_summary_off",
    }
}

/// What each decorations choice is called, as the catalog key of its label.
fn decorations_key(choice: ThemeDecorations) -> &'static str {
    match choice {
        ThemeDecorations::Shown => "settings.toggle.show",
        ThemeDecorations::Hidden => "settings.toggle.hide",
    }
}

/// One line next to the decorations choice, as the catalog key of its summary.
fn decorations_summary_key(choice: ThemeDecorations) -> &'static str {
    match choice {
        ThemeDecorations::Shown => "settings.appearance.theme.decorations_summary_shown",
        ThemeDecorations::Hidden => "settings.appearance.theme.decorations_summary_hidden",
    }
}

/// What each border choice is called, as the catalog key of its label.
fn borders_key(choice: PanelBorders) -> &'static str {
    match choice {
        PanelBorders::Off => "settings.toggle.off",
        PanelBorders::Theme => "settings.appearance.theme.panel_borders_theme",
        PanelBorders::Neutral => "settings.appearance.theme.panel_borders_neutral",
        PanelBorders::Custom => "settings.appearance.theme.panel_borders_custom",
    }
}

/// One line next to the border choice, as the catalog key of its summary.
fn borders_summary_key(choice: PanelBorders) -> &'static str {
    match choice {
        PanelBorders::Off => "settings.appearance.theme.panel_borders_summary_off",
        PanelBorders::Theme => "settings.appearance.theme.panel_borders_summary_theme",
        PanelBorders::Neutral => "settings.appearance.theme.panel_borders_summary_neutral",
        PanelBorders::Custom => "settings.appearance.theme.panel_borders_summary_custom",
    }
}

/// What a custom background file is, by extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    /// `None` for a file that is neither an image nor a video.
    fn of(path: &Path) -> Option<Self> {
        if video::is_video(path) {
            Some(Self::Video)
        } else if custom_background::is_media(path) {
            Some(Self::Image)
        } else {
            None
        }
    }

    fn prompt_key(self) -> &'static str {
        match self {
            Self::Image => "settings.appearance.theme.background_prompt_image",
            Self::Video => "settings.appearance.theme.background_prompt_video",
        }
    }

    /// What a picked file of the wrong kind is told (after its name).
    fn mismatch_key(self) -> &'static str {
        match self {
            Self::Image => "settings.appearance.theme.background_not_image",
            Self::Video => "settings.appearance.theme.background_not_video",
        }
    }
}

/// Where the background comes from: the theme, or a file of the person's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackgroundSource {
    Theme,
    Image,
    Video,
}

impl BackgroundSource {
    const ALL: [Self; 3] = [Self::Theme, Self::Image, Self::Video];

    fn of(custom: Option<&CustomBackground>) -> Self {
        match custom {
            None => Self::Theme,
            Some(c) if c.is_video() => Self::Video,
            Some(_) => Self::Image,
        }
    }

    /// The file kind choosing this source asks for; `None` is the theme's own.
    fn kind(self) -> Option<MediaKind> {
        match self {
            Self::Theme => None,
            Self::Image => Some(MediaKind::Image),
            Self::Video => Some(MediaKind::Video),
        }
    }

    fn label_key(self) -> &'static str {
        match self {
            Self::Theme => "settings.appearance.theme.background_source_theme",
            Self::Image => "settings.appearance.theme.background_source_image",
            Self::Video => "settings.appearance.theme.background_source_video",
        }
    }

    fn summary_key(self) -> &'static str {
        match self {
            Self::Theme => "settings.appearance.theme.background_summary_theme",
            Self::Image => "settings.appearance.theme.background_summary_image",
            Self::Video => "settings.appearance.theme.background_summary_video",
        }
    }
}

/// What each fit is called, as the catalog key of its label.
fn fit_key(fit: Fit) -> &'static str {
    match fit {
        Fit::Cover => "settings.appearance.theme.background_fit_cover",
        Fit::Contain => "settings.appearance.theme.background_fit_contain",
        Fit::Center => "settings.appearance.theme.background_fit_center",
        Fit::Tile => "settings.appearance.theme.background_fit_tile",
    }
}

/// One line next to the fit choice, as the catalog key of its summary.
fn fit_summary_key(fit: Fit) -> &'static str {
    match fit {
        Fit::Cover => "settings.appearance.theme.background_fit_summary_cover",
        Fit::Contain => "settings.appearance.theme.background_fit_summary_contain",
        Fit::Center => "settings.appearance.theme.background_fit_summary_center",
        Fit::Tile => "settings.appearance.theme.background_fit_summary_tile",
    }
}

/// The position picker's nine anchors, row by row from the top left, with
/// the catalog key of each one's name.
const ANCHORS: [((f32, f32), &str); 9] = [
    (
        (0., 0.),
        "settings.appearance.theme.background_anchor_top_left",
    ),
    ((0.5, 0.), "settings.appearance.theme.background_anchor_top"),
    (
        (1., 0.),
        "settings.appearance.theme.background_anchor_top_right",
    ),
    (
        (0., 0.5),
        "settings.appearance.theme.background_anchor_left",
    ),
    (
        (0.5, 0.5),
        "settings.appearance.theme.background_anchor_center",
    ),
    (
        (1., 0.5),
        "settings.appearance.theme.background_anchor_right",
    ),
    (
        (0., 1.),
        "settings.appearance.theme.background_anchor_bottom_left",
    ),
    (
        (0.5, 1.),
        "settings.appearance.theme.background_anchor_bottom",
    ),
    (
        (1., 1.),
        "settings.appearance.theme.background_anchor_bottom_right",
    ),
];

/// Which anchor `position` sits on; `None` for one set by hand in between.
fn anchor_of(position: (f32, f32)) -> Option<usize> {
    ANCHORS
        .iter()
        .position(|((x, y), _)| (position.0 - x).abs() < 0.01 && (position.1 - y).abs() < 0.01)
}

/// The custom background showing `path`: a new file keeps the fit, position
/// and the rest of the background it replaces.
fn with_file(current: Option<&CustomBackground>, path: PathBuf) -> CustomBackground {
    match current {
        Some(current) => CustomBackground {
            path,
            ..current.clone()
        },
        None => CustomBackground::for_file(path),
    }
}

/// Change one thing of the custom background, if there is one, and save it.
fn edit_background(cx: &mut App, edit: impl FnOnce(&mut CustomBackground)) {
    let Some(mut custom) = custom_background::custom(cx).cloned() else {
        return;
    };
    edit(&mut custom);
    custom_background::set_custom(Some(custom), true, cx);
}

/// Sharing themes: the link field and how the last import or export went.
pub(super) struct ThemeShare {
    url: Entity<InputState>,
    /// `(text, failed)`.
    note: Option<(String, bool)>,
    /// A link being downloaded.
    busy: bool,
    _url: Subscription,
}

impl ThemeShare {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let placeholder = language::text(cx, "settings.appearance.theme.import_placeholder");
        let url = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(
            &url,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let link = input.read(cx).value().trim().to_string();
                    if !link.is_empty() {
                        input.update(cx, |s, cx| s.set_value("", window, cx));
                        this.import_theme_link(link, cx);
                    }
                }
            },
        );
        Self {
            url,
            note: None,
            busy: false,
            _url: subscription,
        }
    }
}

impl SettingsView {
    fn theme_note(&mut self, note: Result<String, String>, cx: &mut Context<Self>) {
        self.theme_share.note = Some(match note {
            Ok(text) => (text, false),
            Err(text) => (text, true),
        });
        cx.notify();
    }

    fn install_theme(&mut self, text: Result<String, String>, cx: &mut Context<Self>) {
        let added = language::text(cx, "settings.appearance.theme.added");
        let switched = language::text(cx, "settings.appearance.theme.added_hint");
        let result = text.and_then(|text| themes::install_shared(&text, cx));
        self.theme_note(
            result.map(|name| format!("{added} \u{201c}{name}\u{201d} {switched}")),
            cx,
        );
    }

    /// Import… : pick `.gentletheme` (or theme `.json`) files.
    fn import_theme_files(&mut self, cx: &mut Context<Self>) {
        let prompt = language::text(cx, "settings.appearance.theme.import_prompt");
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.import_theme_paths(paths, cx));
        })
        .detach();
    }

    fn import_theme_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let couldnt_read = language::text(cx, "settings.appearance.theme.couldnt_read");
        for path in paths {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("{couldnt_read} {}: {e}", path.display()));
            self.install_theme(text, cx);
        }
    }

    fn import_theme_link(&mut self, link: String, cx: &mut Context<Self>) {
        let couldnt_download = language::text(cx, "settings.appearance.theme.couldnt_download");
        if !(link.starts_with("https://") || link.starts_with("http://")) {
            self.theme_note(
                Err(language::text(cx, "settings.appearance.theme.link_prefix")),
                cx,
            );
            return;
        }
        self.theme_share.busy = true;
        cx.notify();
        let download = cx.background_executor().spawn(async move {
            let agent: ureq::Agent = crate::shared::http::config()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .into();
            let mut response = agent
                .get(&link)
                .call()
                .map_err(|e| format!("{couldnt_download}: {e}"))?;
            if !response.status().is_success() {
                return Err(format!("{couldnt_download}: HTTP {}", response.status()));
            }
            response
                .body_mut()
                .with_config()
                .limit(MAX_DOWNLOAD)
                .read_to_string()
                .map_err(|e| format!("{couldnt_download}: {e}"))
        });
        cx.spawn(async move |this, cx| {
            let text = download.await;
            let _ = this.update(cx, |this, cx| {
                this.theme_share.busy = false;
                this.install_theme(text, cx);
            });
        })
        .detach();
    }

    /// Share: save the theme as one `.gentletheme` file, scene and image inside.
    fn share_theme(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(theme) = cx.global::<themes::Themes>().catalog.get(index).cloned() else {
            return;
        };
        let (stem, text) = match themes::share_text(&theme) {
            Some(Ok(shared)) => shared,
            Some(Err(err)) => {
                let couldnt_share = language::text(cx, "settings.appearance.theme.couldnt_share");
                return self.theme_note(Err(format!("{couldnt_share}: {err}")), cx);
            }
            None => return,
        };
        let saved = language::text(cx, "settings.appearance.theme.saved");
        let saved_hint = language::text(cx, "settings.appearance.theme.saved_hint");
        let couldnt_save = language::text(cx, "settings.appearance.theme.couldnt_save");
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.{SHARE_EXTENSION}")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = std::fs::write(&path, text)
                .map(|()| format!("{saved} {}: {saved_hint}", path.display()))
                .map_err(|e| format!("{couldnt_save}: {e}"));
            let _ = this.update(cx, |this, cx| {
                if written.is_ok() {
                    cx.reveal_path(&path);
                }
                this.theme_note(written, cx);
            });
        })
        .detach();
    }

    /// Visual effects: the window's glass (Transparency, Blur and Opacity
    /// sliders), the theme's decorations and scene motion, motion in the
    /// background, typing kisses and the panel edges.
    pub(super) fn effects_section(&self, cx: &mut Context<Self>) -> Div {
        let state = cx.global::<themes::Themes>();
        let glass = state.glass;
        let active = state.active_theme().clone();
        let decorations = backdrop::decorations(cx);
        let shown = backdrop::shown(cx);
        // Blur softens the theme's own picture or scene; a sky gradient is
        // already soft, and without a backdrop there is nothing to blur.
        let blurrable = shown.is_some_and(|b| b.image.is_some() || b.scene.is_some());
        let moves = shown.is_some_and(backdrop::Backdrop::moves);
        let blur_note = match shown {
            None if active.background.is_some() => {
                language::text(cx, "settings.appearance.theme.blur_hidden")
            }
            _ if !blurrable => language::text(cx, "settings.appearance.theme.blur_none"),
            Some(b) if b.scene.is_some() && b.image.is_none() => {
                language::text(cx, "settings.appearance.theme.blur_scene")
            }
            Some(b) if b.scene.is_some() => {
                language::text(cx, "settings.appearance.theme.blur_picture_and_scene")
            }
            _ => language::text(cx, "settings.appearance.theme.blur_hint"),
        };
        let scene_stopped = language::text(cx, "settings.appearance.theme.scene_stopped");
        section(
            IconName::Droplets,
            language::text(cx, "settings.appearance.theme.window_interface"),
        )
        .child(glass_row(
            language::text(cx, "settings.appearance.theme.transparency"),
            &self.glass.transparency,
            glass.transparency,
            language::text(cx, "settings.appearance.theme.transparency_hint"),
            true,
        ))
        .child(glass_row(
            language::text(cx, "settings.appearance.theme.blur"),
            &self.glass.blur,
            glass.blur,
            blur_note,
            blurrable,
        ))
        .child(glass_row(
            language::text(cx, "settings.appearance.theme.opacity"),
            &self.glass.opacity,
            glass.opacity,
            language::text(cx, "settings.appearance.theme.opacity_hint"),
            true,
        ))
        // Only a theme with decorations has something to hide.
        .when(active.background.is_some(), |d| {
            let labels: Vec<String> = ThemeDecorations::ALL
                .iter()
                .map(|choice| language::text(cx, decorations_key(*choice)))
                .collect();
            d.child(setting(
                language::text(cx, "settings.appearance.theme.decorations"),
                Some(language::text(cx, decorations_summary_key(decorations)).into()),
                ui::segmented(
                    "theme-decorations",
                    &labels,
                    ThemeDecorations::ALL.iter().position(|c| *c == decorations),
                    cx.listener(|_, index: &usize, _, cx| {
                        backdrop::set_decorations(ThemeDecorations::ALL[*index], cx);
                        cx.notify();
                    }),
                ),
            ))
        })
        .when(moves, |d| {
            let motion = backdrop::motion(cx);
            let labels: Vec<String> = backdrop::Motion::ALL
                .iter()
                .map(|m| language::text(cx, m.label_key()))
                .collect();
            let motion_tooltip =
                language::text(cx, "settings.appearance.theme.scene_motion_tooltip");
            // What the choice does, or why
            // the power state overrides it; the rules sit in the tooltip.
            let note = language::text(
                cx,
                backdrop::power_note_key(cx).unwrap_or_else(|| motion.summary_key()),
            );
            d.child(setting(
                language::text(cx, "settings.appearance.theme.scene_motion"),
                Some(note.into()),
                h_flex()
                    .gap_2()
                    .child(ui::segmented(
                        "backdrop-motion",
                        &labels,
                        backdrop::Motion::ALL.iter().position(|m| *m == motion),
                        cx.listener(|_, index: &usize, _, cx| {
                            backdrop::set_motion(backdrop::Motion::ALL[*index], cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        // Informational only: no click, just the tooltip.
                        div()
                            .id("backdrop-motion-info")
                            .flex_none()
                            .child(Icon::new(IconName::Info).xsmall().text_color(ui::faint()))
                            // Three short lines: the tooltip has no width of its own.
                            .tooltip(move |window, cx| {
                                ui::tooltip(motion_tooltip.clone()).build(window, cx)
                            }),
                    ),
            ))
            .child(setting(
                language::text(cx, "settings.appearance.theme.animate_working"),
                Some(language::text(cx, "settings.appearance.theme.animate_working_hint").into()),
                switch(
                    "animate-working",
                    backdrop::animate_while_working(cx),
                    cx.listener(|_, on: &bool, _, cx| {
                        backdrop::set_animate_while_working(*on, cx);
                        cx.notify();
                    }),
                ),
            ))
        })
        // Always offered: it covers Agent UI motion too, not only scenes.
        .child(setting(
            language::text(cx, "settings.appearance.theme.animate_unfocused"),
            Some(language::text(cx, "settings.appearance.theme.animate_unfocused_hint").into()),
            switch(
                "animate-unfocused",
                backdrop::animate_unfocused(cx),
                cx.listener(|_, on: &bool, _, cx| {
                    backdrop::set_animate_unfocused(*on, cx);
                    cx.notify();
                }),
            ),
        ))
        .child({
            let choice = crate::shared::kisses::typing(cx);
            let labels: Vec<String> = TypingKisses::ALL
                .iter()
                .map(|choice| language::text(cx, kisses_key(*choice)))
                .collect();
            setting(
                language::text(cx, "settings.appearance.theme.typing_kisses"),
                Some(language::text(cx, kisses_summary_key(choice)).into()),
                ui::segmented(
                    "typing-kisses",
                    &labels,
                    TypingKisses::ALL.iter().position(|c| *c == choice),
                    cx.listener(|_, index: &usize, _, cx| {
                        crate::shared::kisses::set_typing(TypingKisses::ALL[*index], cx);
                        cx.notify();
                    }),
                ),
            )
        })
        .child(self.panel_borders_row(cx))
        .when(Grid::QUAD.columns(self.preview_fit()).is_none(), |d| {
            d.child(widen_note(cx))
        })
        .when(active.oled, |d| {
            d.child(div().pt_2().child(note(
                Tone::Info,
                language::text(cx, "settings.appearance.theme.oled"),
            )))
        })
        .when_some(backdrop::scene_error(&active.name), |d, error| {
            d.child(
                div()
                    .pt_2()
                    .child(note(Tone::Danger, format!("{scene_stopped}: {error}"))),
            )
        })
    }

    /// Panel borders: a miniature of two panels per choice, each with the
    /// edge it draws, or the segmented control where they don't fit. Custom
    /// adds its color picker.
    fn panel_borders_row(&self, cx: &mut Context<Self>) -> Div {
        let choice = crate::shared::panel_borders::choice(cx);
        let selected = PanelBorders::ALL
            .iter()
            .position(|c| *c == choice)
            .unwrap_or_default();
        let labels: Vec<String> = PanelBorders::ALL
            .iter()
            .map(|choice| language::text(cx, borders_key(*choice)))
            .collect();
        let title = language::text(cx, "settings.appearance.theme.panel_borders");
        let picker = (choice == PanelBorders::Custom).then(|| {
            ColorPicker::new(&self.panel_border_color.picker)
                .small()
                .accessibility_label(language::text(
                    cx,
                    "settings.appearance.theme.panel_border_color",
                ))
        });
        let row = match Grid::QUAD.columns(self.preview_fit()) {
            Some(columns) => {
                let choices = PanelBorders::ALL
                    .iter()
                    .zip(labels)
                    .map(|(choice, label)| Choice {
                        label: label.into(),
                        thumb: miniatures::panel_borders(crate::shared::panel_borders::edge_of(
                            *choice, cx,
                        ))
                        .into_any_element(),
                        trailing: None,
                    })
                    .collect();
                stacked(
                    title,
                    None,
                    with_summary(
                        self.choice_grid(
                            Group::PanelBorders,
                            columns,
                            choices,
                            Some(selected),
                            |index, _, cx| {
                                crate::shared::panel_borders::set(PanelBorders::ALL[index], cx)
                            },
                            cx,
                        ),
                        h_flex()
                            .gap_2()
                            .child(
                                self.choice_summary(
                                    Group::PanelBorders,
                                    selected,
                                    |index| borders_summary_key(PanelBorders::ALL[index]),
                                    cx,
                                )
                                .flex_1(),
                            )
                            .children(picker),
                    ),
                )
            }
            None => setting(
                title,
                Some(language::text(cx, borders_summary_key(choice)).into()),
                h_flex()
                    .gap_2()
                    .child(ui::segmented(
                        "panel-borders",
                        &labels,
                        Some(selected),
                        cx.listener(|_, index: &usize, _, cx| {
                            crate::shared::panel_borders::set(PanelBorders::ALL[*index], cx);
                            cx.notify();
                        }),
                    ))
                    .children(picker),
            ),
        };
        // Every row of a settings card has the card's width: this one
        // measures it for the page's miniatures.
        row.relative().child(self.measure_previews(cx))
    }

    /// Typography: the interface size, the Reading Desk and the fonts.
    pub(super) fn typography_section(&self, cx: &mut Context<Self>) -> Div {
        let size = cx.global::<themes::Themes>().interface_size;
        section(
            IconName::ALargeSmall,
            language::text(cx, "settings.appearance.theme.fonts"),
        )
        .child(interface_size_row(size, cx))
        // Above the rows, so a picker opening below never covers it.
        .child(self.reading_desk(cx))
        .children(self.fonts_rows(cx))
    }

    /// Themes: the active one, then the library (a card per theme drawn in
    /// its own colors; a click applies it to every window and remembers it),
    /// searched by name and filtered by kind, and importing one.
    pub(super) fn theme_library_section(&self, cx: &mut Context<Self>) -> Div {
        let state = cx.global::<themes::Themes>();
        let active = state.active_theme().clone();
        let groups = [
            (themes::Source::Gentle, "Gentle Shell".to_string()),
            (
                themes::Source::App,
                language::text(cx, "settings.appearance.theme.group_animated"),
            ),
            (
                themes::Source::Pi,
                language::text(cx, "settings.appearance.theme.group_pi"),
            ),
            (
                themes::Source::Builtin,
                language::text(cx, "settings.appearance.theme.group_popular"),
            ),
        ];
        let query = self.theme_search.read(cx).value().trim().to_lowercase();
        let filter = self.theme_filter;
        let kind = language::text(cx, ThemeFilter::of(&active).label_key());
        let filters: Vec<String> = ThemeFilter::ALL
            .iter()
            .map(|f| language::text(cx, f.label_key()))
            .collect();
        let columns = Grid::THEME.columns(self.preview_fit());
        let mut card = section(
            IconName::Sparkles,
            language::text(cx, "settings.appearance.theme.library"),
        )
        .child(
            v_flex()
                .debug_selector(|| "settings-active-theme".into())
                .relative()
                .w_full()
                .gap_0p5()
                .p_3()
                .mb_2()
                .rounded_lg()
                .bg(ui::well())
                .child(ui::section_label(language::text(
                    cx,
                    "settings.appearance.themes.active",
                )))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui::fg())
                        .child(active.name.clone()),
                )
                .child(div().text_xs().text_color(ui::muted()).child(kind))
                // Full card width: measures it for the page's miniatures.
                .child(self.measure_previews(cx)),
        )
        .child(
            h_flex()
                .gap_2()
                .pb_1()
                .flex_wrap()
                .child(
                    ui::field()
                        .flex_1()
                        .min_w(rems(160. / 16.))
                        .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.theme_search).appearance(false).small()),
                        ),
                )
                .child(ui::segmented(
                    "theme-filter",
                    &filters,
                    ThemeFilter::ALL.iter().position(|f| *f == filter),
                    cx.listener(|this, index: &usize, _, cx| {
                        this.theme_filter = ThemeFilter::ALL[*index];
                        cx.notify();
                    }),
                )),
        );
        let active = cx.global::<themes::Themes>().active;
        let input = input_style::style(cx);
        let mut shown = false;
        for (place, (source, label)) in groups.into_iter().enumerate() {
            let entries: Vec<(usize, themes::Theme)> = cx
                .global::<themes::Themes>()
                .catalog
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    t.source == source
                        && filter.admits(t)
                        && (query.is_empty() || t.name.to_lowercase().contains(&query))
                })
                .map(|(i, t)| (i, t.clone()))
                .collect();
            if entries.is_empty() {
                continue;
            }
            shown = true;
            let grid = match columns {
                Some(columns) => {
                    let selected = entries.iter().position(|(i, _)| *i == active);
                    let choices = entries
                        .iter()
                        .map(|(i, t)| theme_choice(*i, t, input, cx))
                        .collect();
                    let indices: Vec<usize> = entries.into_iter().map(|(i, _)| i).collect();
                    self.choice_grid(
                        Group::Themes(place),
                        columns,
                        choices,
                        selected,
                        move |index, _, cx| themes::select(indices[index], cx),
                        cx,
                    )
                }
                None => div().grid().grid_cols(4).gap_2().children(
                    entries
                        .into_iter()
                        .map(|(i, t)| theme_card(i, &t, i == active, cx)),
                ),
            };
            card = card
                .child(div().pt_2().pb_1p5().child(ui::section_label(label)))
                .child(grid);
        }
        if columns.is_none() {
            card = card.child(div().pt_2().child(widen_note(cx)));
        }
        if !shown {
            card = card.child(
                div()
                    .py_3()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "settings.appearance.themes.no_match")),
            );
        }
        card.child(div().pt_3().child(self.share_bar(cx)))
    }

    /// Above the animated themes: how to get more, and importing them.
    fn share_bar(&self, cx: &mut Context<Self>) -> Div {
        let share = &self.theme_share;
        v_flex()
            .gap_2()
            .pb_2()
            .child(
                div()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(
                        cx,
                        "settings.appearance.theme.share_description",
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(super::layout::field(
                            h_flex()
                                .gap_2()
                                .child(Icon::new(IconName::Link).xsmall().text_color(ui::faint()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&share.url).appearance(false).small()),
                                ),
                            false,
                        )),
                    )
                    .when(share.busy, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(language::text(cx, "settings.appearance.theme.downloading")),
                        )
                    })
                    .child(
                        ActionButton::new("theme-import")
                            .small()
                            .icon(Icon::new(IconName::Download))
                            .label(language::text(cx, "settings.appearance.theme.import"))
                            .on_click(cx.listener(|this, _, _, cx| this.import_theme_files(cx))),
                    )
                    .when_some(themes::app_themes_dir(), |d, dir| {
                        d.child(
                            ActionButton::new("theme-folder")
                                .small()
                                .secondary()
                                .icon(Icon::new(IconName::FolderOpen))
                                .tooltip(language::text(
                                    cx,
                                    "settings.appearance.theme.open_folder",
                                ))
                                .on_click(move |_, _, cx| {
                                    let _ = std::fs::create_dir_all(&dir);
                                    cx.open_url(&format!("file://{}", dir.display()))
                                }),
                        )
                    }),
            )
            .when_some(share.note.clone(), |d, (text, failed)| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(if failed { ui::danger() } else { ui::success() })
                        .child(text),
                )
            })
    }

    /// Theme files dropped on the page are imported; the first image or
    /// video among them becomes the custom background.
    pub(super) fn theme_drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let themes: Vec<PathBuf> = paths
            .paths()
            .iter()
            .filter(|p| {
                p.extension()
                    .is_some_and(|x| x == SHARE_EXTENSION || x == "json")
            })
            .cloned()
            .collect();
        if !themes.is_empty() {
            self.import_theme_paths(themes, cx);
        }
        if let Some(media) = paths.paths().iter().find(|p| MediaKind::of(p).is_some()) {
            self.use_background_file(media.clone(), None, cx);
        }
    }

    /// Ask for an image or a video file to show as the background.
    fn pick_background(&mut self, kind: MediaKind, cx: &mut Context<Self>) {
        let prompt = language::text(cx, kind.prompt_key());
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.use_background_file(path, Some(kind), cx)
            });
        })
        .detach();
    }

    /// Show `path` as the background when it is an image or a video (of the
    /// `wanted` kind, when one was asked for); otherwise say why not.
    fn use_background_file(
        &mut self,
        path: PathBuf,
        wanted: Option<MediaKind>,
        cx: &mut Context<Self>,
    ) {
        match (MediaKind::of(&path), wanted) {
            (Some(kind), Some(wanted)) if kind != wanted => {
                self.background_mismatch(&path, wanted, cx)
            }
            (Some(_), _) => {
                let next = with_file(custom_background::custom(cx), path);
                self.set_custom_background(Some(next), cx);
            }
            (None, Some(wanted)) => self.background_mismatch(&path, wanted, cx),
            (None, None) => {}
        }
    }

    fn background_mismatch(&mut self, path: &Path, wanted: MediaKind, cx: &mut Context<Self>) {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let why = language::text(cx, wanted.mismatch_key());
        self.custom_background.note = Some(format!("\u{201c}{name}\u{201d} {why}"));
        cx.notify();
    }

    /// Set (or, with `None`, remove) the custom background and save it; the
    /// sliders start again from what it holds.
    fn set_custom_background(&mut self, custom: Option<CustomBackground>, cx: &mut Context<Self>) {
        custom_background::set_custom(custom, true, cx);
        self.custom_background = BackgroundControls::new(cx);
        cx.notify();
    }

    /// Background: the theme's own, or an image or video of the person's
    /// over any theme, with how it fits, where it sits, how dim it is, its
    /// parallax and, for a video, how it plays.
    pub(super) fn background_section(&self, cx: &mut Context<Self>) -> Div {
        let current = custom_background::custom(cx).cloned();
        let source = BackgroundSource::of(current.as_ref());
        let labels: Vec<String> = BackgroundSource::ALL
            .iter()
            .map(|s| language::text(cx, s.label_key()))
            .collect();
        let video_error = backdrop::video_error(cx).map(|error| video_error_text(&error, cx));
        section(
            IconName::Image,
            language::text(cx, "settings.appearance.theme.background"),
        )
        .child(setting(
            language::text(cx, "settings.appearance.theme.background_source"),
            Some(language::text(cx, source.summary_key()).into()),
            ui::segmented(
                "background-source",
                &labels,
                BackgroundSource::ALL.iter().position(|s| *s == source),
                cx.listener(|this, index: &usize, _, cx| {
                    match BackgroundSource::ALL[*index].kind() {
                        Some(kind) => this.pick_background(kind, cx),
                        None => this.set_custom_background(None, cx),
                    }
                }),
            ),
        ))
        .when_some(current, |d, custom| {
            d.children(self.custom_background_rows(&custom, cx))
        })
        .when_some(self.custom_background.note.clone(), |d, text| {
            d.child(div().pt_2().child(note(Tone::Danger, text)))
        })
        .when_some(video_error, |d, text| {
            d.child(div().pt_2().child(note(Tone::Danger, text)))
        })
    }

    /// The rows under Source while a custom background is set.
    fn custom_background_rows(
        &self,
        custom: &CustomBackground,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let kind = if custom.is_video() {
            MediaKind::Video
        } else {
            MediaKind::Image
        };
        let file_name = custom.path.file_name().map_or_else(
            || custom.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let fit_labels: Vec<String> = Fit::ALL
            .iter()
            .map(|fit| language::text(cx, fit_key(*fit)))
            .collect();
        let fit_selected = Fit::ALL
            .iter()
            .position(|f| *f == custom.fit)
            .unwrap_or_default();
        let fit_title = language::text(cx, "settings.appearance.theme.background_fit");
        let fit_row = match Grid::QUAD.columns(self.preview_fit()) {
            Some(columns) => {
                let choices = Fit::ALL
                    .iter()
                    .zip(fit_labels)
                    .map(|(fit, label)| Choice {
                        label: label.into(),
                        thumb: miniatures::background_fit(*fit).into_any_element(),
                        trailing: None,
                    })
                    .collect();
                stacked(
                    fit_title,
                    None,
                    with_summary(
                        self.choice_grid(
                            Group::BackgroundFit,
                            columns,
                            choices,
                            Some(fit_selected),
                            |index, _, cx| edit_background(cx, |c| c.fit = Fit::ALL[index]),
                            cx,
                        ),
                        self.choice_summary(
                            Group::BackgroundFit,
                            fit_selected,
                            |index| fit_summary_key(Fit::ALL[index]),
                            cx,
                        ),
                    ),
                )
            }
            None => setting(
                fit_title,
                Some(language::text(cx, fit_summary_key(custom.fit)).into()),
                ui::segmented(
                    "background-fit",
                    &fit_labels,
                    Some(fit_selected),
                    cx.listener(|_, index: &usize, _, cx| {
                        edit_background(cx, |c| c.fit = Fit::ALL[*index]);
                        cx.notify();
                    }),
                ),
            ),
        };
        // Keeping the scene only means something when the theme has one.
        let theme_scene = cx
            .global::<themes::Themes>()
            .active_theme()
            .background
            .as_ref()
            .is_some_and(|b| b.scene.is_some());
        let controls = &self.custom_background;
        let mut rows = vec![
            setting(
                language::text(cx, "settings.appearance.theme.background_file"),
                Some(file_name.into()),
                h_flex()
                    .gap_2()
                    .child(
                        ActionButton::new("background-change")
                            .small()
                            .secondary()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(language::text(
                                cx,
                                "settings.appearance.theme.background_change",
                            ))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick_background(kind, cx)),
                            ),
                    )
                    .child(
                        ActionButton::new("background-remove")
                            .small()
                            .secondary()
                            .icon(Icon::new(IconName::Trash))
                            .label(language::text(
                                cx,
                                "settings.appearance.theme.background_remove",
                            ))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_custom_background(None, cx)),
                            ),
                    ),
            ),
            fit_row,
            setting(
                language::text(cx, "settings.appearance.theme.background_position"),
                Some(
                    language::text(cx, "settings.appearance.theme.background_position_hint").into(),
                ),
                anchor_picker(anchor_of(custom.position), cx),
            ),
            slider_row(
                language::text(cx, "settings.appearance.theme.background_dim"),
                &controls.dim,
                format!("{:.0}%", custom.dim * 100.),
                language::text(cx, "settings.appearance.theme.background_dim_hint"),
                true,
            ),
            slider_row(
                language::text(cx, "settings.appearance.theme.background_parallax"),
                &controls.parallax,
                if custom.parallax > 0. {
                    format!("{:.0}%", custom.parallax * 100.)
                } else {
                    language::text(cx, "settings.toggle.off")
                },
                language::text(cx, "settings.appearance.theme.background_parallax_hint"),
                true,
            ),
        ];
        if theme_scene {
            rows.push(setting(
                language::text(cx, "settings.appearance.theme.background_keep_scene"),
                Some(
                    language::text(cx, "settings.appearance.theme.background_keep_scene_hint")
                        .into(),
                ),
                switch(
                    "background-keep-scene",
                    custom.keep_scene,
                    cx.listener(|_, on: &bool, _, cx| {
                        edit_background(cx, |c| c.keep_scene = *on);
                        cx.notify();
                    }),
                ),
            ));
        }
        if kind == MediaKind::Video {
            rows.push(slider_row(
                language::text(cx, "settings.appearance.theme.background_speed"),
                &controls.speed,
                format!("{:.2}\u{d7}", custom.video_speed),
                language::text(cx, "settings.appearance.theme.background_speed_hint"),
                true,
            ));
            rows.push(setting(
                language::text(cx, "settings.appearance.theme.background_loop"),
                Some(language::text(cx, "settings.appearance.theme.background_loop_hint").into()),
                switch(
                    "background-loop",
                    custom.looping,
                    cx.listener(|_, on: &bool, _, cx| {
                        edit_background(cx, |c| c.looping = *on);
                        cx.notify();
                    }),
                ),
            ));
            rows.push(setting(
                language::text(cx, "settings.appearance.theme.background_pause_battery"),
                Some(
                    language::text(
                        cx,
                        "settings.appearance.theme.background_pause_battery_hint",
                    )
                    .into(),
                ),
                switch(
                    "background-pause-battery",
                    custom.pause_on_battery,
                    cx.listener(|_, on: &bool, _, cx| {
                        edit_background(cx, |c| c.pause_on_battery = *on);
                        cx.notify();
                    }),
                ),
            ));
        }
        rows
    }
}

/// Why the background video can't play, for the person.
fn video_error_text(error: &VideoError, cx: &App) -> String {
    match error {
        VideoError::Open(detail) => format!(
            "{}: {detail}",
            language::text(cx, "settings.appearance.theme.background_video_open")
        ),
        VideoError::Codec(detail) if detail.is_empty() => {
            language::text(cx, "settings.appearance.theme.background_video_codec")
        }
        VideoError::Codec(detail) => format!(
            "{}: {detail}",
            language::text(cx, "settings.appearance.theme.background_video_codec")
        ),
        VideoError::Unsupported => {
            language::text(cx, "settings.appearance.theme.background_video_unsupported")
        }
    }
}

/// Where the background sits: a 3×3 grid of anchors, `selected` lit.
fn anchor_picker(selected: Option<usize>, cx: &mut Context<SettingsView>) -> Div {
    let cell = rems(22. / 16.);
    v_flex().gap_1().children((0..3).map(|row| {
        h_flex().gap_1().children((0..3).map(|column| {
            let index = row * 3 + column;
            let (position, key) = ANCHORS[index];
            let name = language::text(cx, key);
            let on = selected == Some(index);
            div()
                .id(("background-anchor", index))
                .size(cell)
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(if on { ui::accent() } else { ui::border() })
                .bg(if on {
                    ui::accent().opacity(0.16)
                } else {
                    ui::well()
                })
                .cursor_pointer()
                .hover(|d| d.bg(ui::surface_hover()))
                .child(div().size(rems(6. / 16.)).rounded_full().bg(if on {
                    ui::accent()
                } else {
                    ui::faint()
                }))
                .tooltip(move |window, cx| ui::tooltip(name.clone()).build(window, cx))
                .on_click(cx.listener(move |_, _, _, cx| {
                    edit_background(cx, |c| c.position = position);
                    cx.notify();
                }))
        }))
    }))
}

/// The custom background's sliders (dim, parallax, video speed), each in
/// hundredths of its value, and how the last pick or drop went.
pub(super) struct BackgroundControls {
    dim: Entity<SliderState>,
    parallax: Entity<SliderState>,
    speed: Entity<SliderState>,
    /// Why the last picked file wasn't used.
    note: Option<String>,
    _changes: [Subscription; 3],
}

impl BackgroundControls {
    /// Seeded from the saved custom background (else the defaults a new one
    /// starts with).
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        let seed = custom_background::custom(cx).cloned().unwrap_or_default();
        let (slowest, fastest) = VideoSource::SPEEDS;
        let dim_range = (0., MAX_DIM * 100., 1.);
        let (dim, a) = background_slider(seed.dim, dim_range, |c, v| c.dim = v, cx);
        let parallax_range = (0., MAX_PARALLAX * 100., 1.);
        let (parallax, b) =
            background_slider(seed.parallax, parallax_range, |c, v| c.parallax = v, cx);
        let speed_range = (slowest * 100., fastest * 100., 5.);
        let (speed, c) =
            background_slider(seed.video_speed, speed_range, |c, v| c.video_speed = v, cx);
        Self {
            dim,
            parallax,
            speed,
            note: None,
            _changes: [a, b, c],
        }
    }
}

/// One custom background slider at `value`, shown in hundredths within
/// `(min, max, step)`, setting its part with `set`. Dragging applies live;
/// settings.json is written once, on release.
fn background_slider(
    value: f32,
    (min, max, step): (f32, f32, f32),
    set: fn(&mut CustomBackground, f32),
    cx: &mut Context<SettingsView>,
) -> (Entity<SliderState>, Subscription) {
    let slider = cx.new(|_| {
        SliderState::new()
            .min(min)
            .max(max)
            .step(step)
            .default_value((value * 100.).round().clamp(min, max))
    });
    let subscription = cx.subscribe(&slider, move |_, _, event: &SliderEvent, cx| {
        let (value, persist) = match event {
            SliderEvent::Change(value) => (value.start(), false),
            SliderEvent::Release(value) => (value.start(), true),
        };
        let Some(mut custom) = custom_background::custom(cx).cloned() else {
            return;
        };
        set(&mut custom, value / 100.);
        custom_background::set_custom(Some(custom), persist, cx);
        cx.notify();
    });
    (slider, subscription)
}

/// Panel borders' custom color: the picker, seeded with the saved color
/// (else the theme's border, so a first pick starts from what Theme shows).
pub(super) struct PanelBorderColor {
    picker: Entity<ColorPickerState>,
    _change: Subscription,
}

impl PanelBorderColor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let initial =
            crate::shared::panel_borders::custom_color(cx).unwrap_or_else(ui::border_strong);
        let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(initial));
        let change = cx.subscribe(&picker, |_, _, event: &ColorPickerEvent, cx| {
            let ColorPickerEvent::Change(Some(color)) = event else {
                return;
            };
            crate::shared::panel_borders::set_color(*color, cx);
            cx.notify();
        });
        Self {
            picker,
            _change: change,
        }
    }
}

/// The Appearance sliders, 0–100 % each (`themes::Glass`).
pub(super) struct GlassSliders {
    transparency: Entity<SliderState>,
    blur: Entity<SliderState>,
    opacity: Entity<SliderState>,
    _changes: [Subscription; 3],
}

impl GlassSliders {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        let glass = cx.global::<themes::Themes>().glass;
        let (transparency, a) = glass_slider(glass.transparency, |g, v| g.transparency = v, cx);
        let (blur, b) = glass_slider(glass.blur, |g, v| g.blur = v, cx);
        let (opacity, c) = glass_slider(glass.opacity, |g, v| g.opacity = v, cx);
        Self {
            transparency,
            blur,
            opacity,
            _changes: [a, b, c],
        }
    }
}

/// One Appearance slider at `value` (0–1), setting its part of the glass
/// with `set`. Dragging applies live; the file is written once, on release.
fn glass_slider(
    value: f32,
    set: fn(&mut themes::Glass, f32),
    cx: &mut Context<SettingsView>,
) -> (Entity<SliderState>, Subscription) {
    let slider = cx.new(|_| {
        SliderState::new()
            .min(0.)
            .max(100.)
            .step(1.)
            .default_value((value * 100.).round())
    });
    let subscription = cx.subscribe(&slider, move |_, _, event: &SliderEvent, cx| {
        let (value, persist) = match event {
            SliderEvent::Change(value) => (value.start(), false),
            SliderEvent::Release(value) => (value.start(), true),
        };
        let mut glass = cx.global::<themes::Themes>().glass;
        set(&mut glass, value / 100.);
        themes::set_glass(glass, persist, cx);
    });
    (slider, subscription)
}

/// A labelled 0–100 % slider with a line saying what it does.
fn glass_row(
    label: impl Into<SharedString>,
    slider: &Entity<SliderState>,
    value: f32,
    note: impl Into<SharedString>,
    enabled: bool,
) -> Div {
    let percent = (value * 100.).round();
    slider_row(label, slider, format!("{percent:.0}%"), note, enabled)
}

/// A labelled slider showing `value` after it, with a line saying what it does.
fn slider_row(
    label: impl Into<SharedString>,
    slider: &Entity<SliderState>,
    value: String,
    note: impl Into<SharedString>,
    enabled: bool,
) -> Div {
    let label = label.into();
    setting(
        label.clone(),
        Some(note.into()),
        h_flex()
            .w(rems(260. / 16.))
            .max_w_full()
            .gap_3()
            .child(
                div().flex_1().min_w_0().child(
                    Slider::new(slider)
                        .horizontal()
                        .disabled(!enabled)
                        .accessibility_label(label),
                ),
            )
            .child(
                div()
                    .w(rems(44. / 16.))
                    .text_right()
                    .text_size(ui::code_rems(13.))
                    .font_family(ui::mono())
                    .text_color(if enabled { ui::fg() } else { ui::faint() })
                    .child(value),
            ),
    )
}

/// Interface size: smaller and bigger a step at a time (also via the
/// command key's shortcuts), back to 100 %, and the size now.
fn interface_size_row(size: u16, cx: &App) -> Div {
    use crate::app::shortcuts::command_hint;
    let keys = format!(
        "{} {} · {} {} · {} {}",
        command_hint("=", cx),
        language::text(cx, "settings.appearance.theme.size_keys_bigger"),
        command_hint("-", cx),
        language::text(cx, "settings.appearance.theme.size_keys_smaller"),
        command_hint("0", cx),
        language::text(cx, "settings.appearance.theme.size_keys_resets")
    );
    setting(
        language::text(cx, "settings.appearance.theme.interface_size"),
        Some(keys.into()),
        h_flex()
            .gap_2()
            .when(size != interface_size::DEFAULT, |d| {
                d.child(
                    ActionButton::new("interface-reset")
                        .small()
                        .secondary()
                        .label(language::text(cx, "settings.appearance.theme.size_reset"))
                        .on_click(|_, _, cx| {
                            themes::set_interface_size(interface_size::DEFAULT, cx)
                        }),
                )
            })
            .child(
                h_flex()
                    .gap_1()
                    .p_0p5()
                    .rounded_lg()
                    .bg(ui::well())
                    .border_1()
                    .border_color(ui::border())
                    .child(
                        ActionButton::new("interface-smaller")
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Minus))
                            .tooltip(language::text(cx, "settings.appearance.theme.size_smaller"))
                            .disabled(size <= interface_size::MIN)
                            .on_click(move |_, _, cx| {
                                themes::set_interface_size(interface_size::smaller(size), cx)
                            }),
                    )
                    .child(
                        div()
                            .w(rems(48. / 16.))
                            .text_center()
                            .text_size(ui::code_rems(13.))
                            .font_family(ui::mono())
                            .text_color(ui::fg())
                            .child(format!("{size}%")),
                    )
                    .child(
                        ActionButton::new("interface-bigger")
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Plus))
                            .tooltip(language::text(cx, "settings.appearance.theme.size_bigger"))
                            .disabled(size >= interface_size::MAX)
                            .on_click(move |_, _, cx| {
                                themes::set_interface_size(interface_size::bigger(size), cx)
                            }),
                    ),
            ),
    )
}

/// A theme's card colors: red, yellow, green, cyan, blue, magenta, then the
/// accent.
fn swatches(theme: &themes::Theme) -> impl Iterator<Item = u32> {
    [1usize, 3, 2, 6, 4, 5]
        .map(|i| theme.ansi[i])
        .into_iter()
        .chain([theme.accent])
}

/// An animated theme's sky, top and bottom.
fn sky(theme: &themes::Theme) -> Option<(u32, u32)> {
    theme
        .background
        .as_ref()
        .filter(|b| b.sky.len() > 1)
        .map(|b| (b.sky[0], b.sky[b.sky.len() - 1]))
}

/// Share, on a theme of the app's own (`.gentletheme`).
fn share_button(index: usize, cx: &mut Context<SettingsView>) -> ActionButton {
    ActionButton::new(("theme-share", index))
        .secondary()
        .xsmall()
        .icon(Icon::new(IconName::Share2))
        .tooltip(language::text(cx, "settings.appearance.theme.share"))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.share_theme(index, cx);
        }))
}

/// A theme in the library's miniatures: a pane drawn in its own palette
/// (opaque, as its colors are), with the composer in use.
fn theme_choice(
    index: usize,
    theme: &themes::Theme,
    input: InputStyle,
    cx: &mut Context<SettingsView>,
) -> Choice {
    let solid = |hex: u32| -> Hsla { rgb(hex).into() };
    let opaque = themes::Glass {
        transparency: 0.,
        blur: 0.,
        opacity: 1.,
    };
    Choice {
        label: theme.name.clone().into(),
        thumb: miniatures::theme(
            ui::Palette::new(theme, opaque),
            input,
            sky(theme).map(|(top, bottom)| (solid(top), solid(bottom))),
            swatches(theme).map(solid),
        )
        .into_any_element(),
        trailing: (theme.source == themes::Source::App)
            .then(|| share_button(index, cx).into_any_element()),
    }
}

fn theme_card(
    index: usize,
    theme: &themes::Theme,
    selected: bool,
    cx: &mut Context<SettingsView>,
) -> Stateful<Div> {
    let solid = |hex: u32| -> Hsla { rgb(hex).into() };
    let swatches = swatches(theme);
    let sky = sky(theme);
    let shareable = theme.source == themes::Source::App;
    div()
        .id(("theme-card", index))
        .flex()
        .flex_col()
        .gap_1p5()
        .p_1p5()
        .rounded_xl()
        .border_2()
        .border_color(if selected { ui::accent() } else { ui::border() })
        .when(selected, |d| d.bg(ui::accent().opacity(0.08)))
        .cursor_pointer()
        .hover(|d| d.bg(ui::surface_hover()))
        .on_click(move |_, _, cx| themes::select(index, cx))
        .child(
            v_flex()
                .gap_2()
                .px_2p5()
                .py_2()
                .rounded_lg()
                .bg(solid(theme.bg))
                // An animated theme's card shows its sky.
                .when_some(sky, |d, (top, bottom)| {
                    d.bg(linear_gradient(
                        180.,
                        linear_color_stop(solid(top), 0.),
                        linear_color_stop(solid(bottom), 1.),
                    ))
                })
                .border_1()
                .border_color(solid(theme.border).opacity(0.7))
                .font_family(ui::mono())
                .text_size(ui::code_rems(12.))
                .child(
                    h_flex()
                        .gap_1()
                        .overflow_hidden()
                        .child(div().text_color(solid(theme.accent)).child("❯"))
                        .child(div().text_color(solid(theme.fg)).child("Aa"))
                        .child(div().text_color(solid(theme.ansi[2])).child("ok"))
                        .child(div().text_color(solid(theme.muted)).child("~/src")),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .children(swatches.map(|c| div().size_2().rounded_full().bg(solid(c)))),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .px(px(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(if selected { ui::fg() } else { ui::muted() })
                        .child(theme.name.clone()),
                )
                .when(selected, |d| {
                    d.child(Icon::new(IconName::Check).xsmall().text_color(ui::accent()))
                })
                .when(shareable, |d| d.child(share_button(index, cx))),
        )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        ANCHORS, BackgroundSource, CustomBackground, Fit, MediaKind, anchor_of, with_file,
    };

    #[test]
    fn background_files_are_told_apart_by_extension() {
        for image in ["a.png", "b.JPG", "c.jpeg", "d.gif", "e.WebP"] {
            assert_eq!(
                MediaKind::of(Path::new(image)),
                Some(MediaKind::Image),
                "{image}"
            );
        }
        for clip in ["a.mp4", "b.MOV", "c.m4v", "d.webm"] {
            assert_eq!(
                MediaKind::of(Path::new(clip)),
                Some(MediaKind::Video),
                "{clip}"
            );
        }
        for other in ["a.gentletheme", "b.json", "c.txt", "png", "d"] {
            assert_eq!(MediaKind::of(Path::new(other)), None, "{other}");
        }
    }

    /// Choosing Theme removes the custom background; Image and Video ask for
    /// a file of their kind; the choice shown follows what is set.
    #[test]
    fn the_source_follows_the_custom_background() {
        assert_eq!(BackgroundSource::of(None), BackgroundSource::Theme);
        assert_eq!(BackgroundSource::Theme.kind(), None);
        let image = CustomBackground::for_file(PathBuf::from("/w/sea.png"));
        assert_eq!(BackgroundSource::of(Some(&image)), BackgroundSource::Image);
        assert_eq!(BackgroundSource::Image.kind(), Some(MediaKind::Image));
        let clip = CustomBackground::for_file(PathBuf::from("/w/sea.mp4"));
        assert_eq!(BackgroundSource::of(Some(&clip)), BackgroundSource::Video);
        assert_eq!(BackgroundSource::Video.kind(), Some(MediaKind::Video));
    }

    /// Changing the file keeps how the background was set up.
    #[test]
    fn a_new_file_keeps_the_background_choices() {
        let mut before = CustomBackground::for_file(PathBuf::from("/w/sea.png"));
        before.fit = Fit::Tile;
        before.position = (1., 0.);
        before.dim = 0.4;
        before.parallax = 0.03;
        before.keep_scene = false;
        let after = with_file(Some(&before), PathBuf::from("/w/rain.mp4"));
        assert_eq!(after.path, PathBuf::from("/w/rain.mp4"));
        assert_eq!(
            (
                after.fit,
                after.position,
                after.dim,
                after.parallax,
                after.keep_scene
            ),
            (Fit::Tile, (1., 0.), 0.4, 0.03, false)
        );
        let fresh = with_file(None, PathBuf::from("/w/rain.mp4"));
        let defaults = CustomBackground::for_file(PathBuf::from("/w/rain.mp4"));
        assert_eq!(
            (fresh.path, fresh.fit, fresh.position, fresh.dim),
            (defaults.path, defaults.fit, defaults.position, defaults.dim)
        );
    }

    #[test]
    fn positions_light_their_anchor_only_when_on_one() {
        for (index, (position, _)) in ANCHORS.iter().enumerate() {
            assert_eq!(anchor_of(*position), Some(index));
        }
        assert_eq!(anchor_of((0.3, 0.5)), None);
        assert_eq!(anchor_of((0.5, 0.995)), Some(7));
    }
}
