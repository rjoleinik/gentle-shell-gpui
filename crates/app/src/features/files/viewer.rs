//! A file pane: an editable, syntax-highlighted source buffer that saves with
//! ⌘S and follows outside writes, or a file's read-only working-tree diff
//! against HEAD. Markdown files also render: in place of the buffer, or
//! beside it, live as you type. Another machine's file (a remote tab's
//! Files) shows the same way but read-only, read there, following its
//! writes there.

use crate::shared::button::ActionButton;
use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use gentle_core::header_layout::{HeaderBudget, needs_action_row};
use gentle_core::preview::{self, Fit, Limits};
use gpui_kit::assets::IconName;
use gpui_kit::component::diff::{
    Diff, DiffFile, DiffFileStatus, DiffHoverHighlight, DiffMode, DiffState,
};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Rope, RopeExt as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::{FrontmatterPlugin, MarkdownExtensions, TextView, TextViewState};
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{content_language, file_icon, human_size, mermaid};
use crate::features::git::{self, Folder};
use crate::shared::language;
use crate::shared::pane::{CloseViewer, ShowInPane};
use crate::shared::ui;
use pi_rpc::remote::relay::{FS_READ_LIMIT, FsFile};

actions!(file_view, [Save]);

/// Key context of a file pane, where ⌘S saves.
const CONTEXT: &str = "GentleFileView";
/// How often an open file is checked for outside writes while it has focus.
const POLL: Duration = Duration::from_millis(800);
/// The same for an unfocused pane, which may be in a hidden tab or
/// workspace: nobody sees it change.
const POLL_UNFOCUSED: Duration = Duration::from_secs(5);
/// How long the header says "Saved".
const SAVED_FLASH: Duration = Duration::from_millis(1600);
/// How long typing pauses before the Markdown preview catches up.
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(150);

enum Body {
    Loading,
    Code(Entity<EditorState>),
    Diff(Entity<DiffState>),
    Notice {
        icon: IconName,
        title: SharedString,
        detail: SharedString,
        /// Over a soft size limit: offers to load it anyway.
        load_anyway: bool,
    },
}

/// Header facts, filled as the content loads.
#[derive(Default)]
struct Meta {
    size: Option<u64>,
    lines: Option<usize>,
    /// The language's own name; `None` when no language claims the file, which
    /// the header names as plain text in the interface language.
    language: Option<&'static str>,
    /// Diff mode: the file's status, additions, deletions.
    change: Option<(DiffFileStatus, usize, usize)>,
    /// Too large for syntax colors (see [`preview::colors`]).
    plain: bool,
}

pub struct FileView {
    path: PathBuf,
    /// Breadcrumb: muted prefix, bold leaf.
    crumbs: (String, String),
    diff: bool,
    /// Where a diff comes from, to load it again past its size limit;
    /// `None` in file mode.
    patch: Option<PatchSource>,
    /// A commit's diff shows its short hash here; `None` is the work tree's.
    commit: Option<String>,
    body: Body,
    meta: Meta,
    /// File mode with an editable buffer; `None` for diffs and notices.
    edit: Option<Editing>,
    /// A Markdown file's view mode and rendered preview; `None` otherwise.
    markdown: Option<Markdown>,
    focus: FocusHandle,
    /// The header's width in the last frame, for fitting its facts.
    header_width: Rc<Cell<f32>>,
    /// How a diff shows its two sides (Unified until the header's toggle or
    /// [`Self::set_diff_mode`] picks another).
    diff_mode: DiffMode,
    /// Long diff lines wrap; `None` follows the mode (Split wraps, so the
    /// new side stays in view) until the header's wrap button picks.
    diff_wrap: Option<bool>,
    /// Another machine's file, shown read-only ([`Self::machine_file`]);
    /// `None` for this computer's.
    remote: Option<Remote>,
}

/// A file on another machine a pane shows, read there.
struct Remote {
    /// The folder there it was opened from (a remote tab's Files root):
    /// the pane belongs to that machine's folder.
    root: Folder,
    /// The file's stamp there when last read.
    stamp: Option<Stamp>,
    _poll: Task<()>,
}

/// What a diff pane runs git for.
#[derive(Clone)]
struct PatchSource {
    /// The repository: here, or on another machine, where git reads it.
    root: Folder,
    /// The path relative to `root`, with `/` separators.
    rel: String,
    /// A commit and its first parent; `None` for the work tree.
    commit: Option<(String, Option<String>)>,
}

/// A diff pane's Split · Unified toggle, in header order.
const DIFF_MODES: [DiffMode; 2] = [DiffMode::Split, DiffMode::Unified];
const DIFF_LABELS: [&str; 2] = ["Split", "Unified"];

/// How a Markdown pane shows its buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MdMode {
    Edit,
    Split,
    Preview,
}

impl MdMode {
    /// In header order.
    const ALL: [MdMode; 3] = [MdMode::Edit, MdMode::Split, MdMode::Preview];
    const LABELS: [&'static str; 3] = ["Edit", "Split", "Preview"];

    /// The mode last picked this session, which new Markdown panes open in.
    fn last() -> Self {
        Self::ALL
            .get(usize::from(LAST_MD_MODE.load(Ordering::Relaxed)))
            .copied()
            .unwrap_or(MdMode::Preview)
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }
}

/// [`MdMode::index`] of the mode last picked; files open rendered until then.
static LAST_MD_MODE: AtomicU8 = AtomicU8::new(2);

/// A Markdown file's rendered side.
struct Markdown {
    mode: MdMode,
    /// The buffer rendered by the same component as agent replies.
    preview: Entity<TextViewState>,
    /// The file's directory: relative links and images resolve against it.
    dir: Arc<Path>,
    images: Arc<EmbeddedImages>,
    /// Mermaid blocks drawn as images.
    diagrams: Arc<mermaid::Diagrams>,
    /// Mermaid blocks in the document: with no renderer installed, the
    /// preview offers to download it.
    diagram_blocks: usize,
    /// Another machine's name, for its file: images and links pointing to
    /// a file there don't open here, and the preview says so for images.
    there: Option<SharedString>,
    /// The document has images (only said for another machine's file).
    has_images: bool,
    _renderer: Subscription,
    mdx: bool,
    /// The editor scroll top last mirrored into the split preview.
    mirrored: Option<Pixels>,
    /// The preview's scroll position and block count when its text was last
    /// replaced: a re-parse that changes the block count resets the list to
    /// the top, and this puts it back.
    restore: Rc<Cell<Option<(ListOffset, usize)>>>,
    /// The rem size the preview's blocks were measured at: the list only
    /// measures them again by itself when its width changes.
    measured_at: Rc<Cell<Option<Pixels>>>,
    _debounce: Task<()>,
    _scroll: Subscription,
    _focus: Subscription,
}

/// The editable buffer against the file on disk.
struct Editing {
    /// The text last read from or written to disk.
    saved: Rope,
    /// The buffer differs from `saved`, or the file is gone from disk.
    dirty: bool,
    /// The file's metadata when `saved` was read or written; `None` once
    /// the file is gone.
    stamp: Option<Stamp>,
    saving: bool,
    /// Briefly set after a save lands, for the header's "Saved".
    just_saved: bool,
    banner: Option<Banner>,
    _changes: Subscription,
    _poll: Task<()>,
    _flash: Task<()>,
}

/// A non-blocking notice above the buffer.
enum Banner {
    /// The file changed on disk under unsaved edits; holds the disk text.
    Conflict(String),
    /// The file is gone from disk.
    Deleted,
    /// The last save failed with this error.
    SaveFailed(SharedString),
}

impl FileView {
    /// Show `path` in an editor with syntax highlighting and line numbers.
    /// ⌘S saves it; outside writes reload a clean buffer and ask before
    /// replacing unsaved edits. Markdown opens in the mode last picked this
    /// session, rendered until one is. A file over its soft size limit
    /// shows a notice that loads it anyway, off the UI thread.
    pub fn open(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            crumbs: ui::split_path(&path),
            meta: Meta {
                language: content_language(&path).1,
                ..Meta::default()
            },
            path,
            diff: false,
            patch: None,
            commit: None,
            body: Body::Loading,
            edit: None,
            markdown: None,
            focus: cx.focus_handle(),
            header_width: Rc::default(),
            diff_mode: DiffMode::Unified,
            diff_wrap: None,
            remote: None,
        };
        // Stat before reading: a write in between shows up as a change.
        let stamp = stamp_of(&this.path);
        match read_text(&this.path, false) {
            Ok((text, size)) => this.show_text(text, size, stamp, false, window, cx),
            Err(notice) => this.show_notice(notice, cx),
        }
        this
    }

    /// Show `path`, a file of `root`, a folder on another machine (a remote
    /// tab's Files), read there and shown read-only: its text, binary and
    /// size notices and Markdown as for a file here, following writes there.
    /// Nothing of it is read from, written to or opened on this computer:
    /// its path there isn't one here. Editing it is that tab's agent's or a
    /// terminal's job there.
    pub fn machine_file(
        root: Folder,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            crumbs: crumbs(&relative_text(&root, &path)),
            meta: Meta {
                language: content_language(&path).1,
                ..Meta::default()
            },
            path,
            diff: false,
            patch: None,
            commit: None,
            body: Body::Loading,
            edit: None,
            markdown: None,
            focus: cx.focus_handle(),
            header_width: Rc::default(),
            diff_mode: DiffMode::Unified,
            diff_wrap: None,
            remote: Some(Remote {
                root,
                stamp: None,
                _poll: Task::ready(()),
            }),
        };
        this.load_there(false, window, cx);
        this
    }

    /// Another machine's file read there off the UI thread, then shown.
    fn load_there(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.remote.as_ref().map(|remote| remote.root.clone()) else {
            return;
        };
        let path = self.path.clone();
        self.body = Body::Loading;
        cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { read_there(&root, &path, asked) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let focused = this.focus.contains_focused(window, cx);
                match read {
                    Ok((text, size, stamp)) => {
                        this.show_text(text, size, Some(stamp), asked, window, cx)
                    }
                    Err(notice) => this.show_notice(notice, cx),
                }
                this.refocus(focused, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The file past its soft size limit: read off the UI thread, then shown.
    fn load_file_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.body = Body::Loading;
        let path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (stamp, read) = cx
                .background_executor()
                .spawn(async move { (stamp_of(&path), read_text(&path, true)) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let focused = this.focus.contains_focused(window, cx);
                match read {
                    Ok((text, size)) => this.show_text(text, size, stamp, true, window, cx),
                    Err(notice) => this.show_notice(notice, cx),
                }
                this.refocus(focused, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Content replaced the notice while the pane had focus: give it to
    /// what takes keys now (the editor or the diff).
    fn refocus(&self, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        if focused {
            let handle = self.focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// Show `notice` in place of content, its text in the interface language.
    fn show_notice(&mut self, notice: Notice, cx: &App) {
        self.meta.size = notice.size.or(self.meta.size);
        let detail = match &notice.detail {
            Detail::Key(key) => language::text(cx, key),
            Detail::Text(text) => text.clone(),
            Detail::TooLarge {
                before,
                after,
                limit,
            } => {
                let size = human_size(notice.size.unwrap_or_default());
                // Over the hard limit there is no kind to name, and the
                // sentence ends the limit with a comma instead of a space.
                let comma = if notice.load_anyway { "" } else { "," };
                format!(
                    "{size} {} {}{comma} {}",
                    language::text(cx, before),
                    human_size(*limit),
                    language::text(cx, after)
                )
            }
        };
        self.body = Body::Notice {
            icon: notice.icon,
            title: language::text(cx, notice.title).into(),
            detail: detail.into(),
            load_anyway: notice.load_anyway,
        };
    }

    /// Put `text` (the file's `size` bytes, read at `stamp`) in the editor;
    /// `asked` when the user loaded it past its soft size limit, so outside
    /// writes are read past it too.
    fn show_text(
        &mut self,
        text: String,
        size: u64,
        stamp: Option<Stamp>,
        asked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.path.clone();
        // Too large for syntax colors: plain text, and Markdown as source.
        let plain = !preview::colors(size);
        self.meta.size = Some(size);
        self.meta.plain = plain;
        let token = content_language(&path).0.filter(|_| !plain);
        let diagrams = Arc::new(mermaid::Diagrams::default());
        let (mut drawing, mut diagram_blocks) = (Vec::new(), 0);
        let preview = (!plain && is_markdown(&path)).then(|| {
            let prepared =
                diagrams.prepare(&text, mermaid::dark(cx), mermaid::ready_cli(cx).as_ref());
            (drawing, diagram_blocks) = (prepared.jobs, prepared.blocks);
            cx.new(|cx| TextViewState::markdown(&prepared.text, cx))
        });
        let editor = cx.new(|cx| {
            let state = EditorState::new(window, cx)
                .line_number(true)
                .soft_wrap(false);
            match token {
                Some(lang) => state.language(lang),
                None => state,
            }
            .default_value(text)
        });
        self.meta.lines = Some(rope_lines(editor.read(cx).text()));
        // Another machine's file has no edits to keep: it follows the file
        // there.
        let there = self.remote.as_ref().map(|remote| remote.root.clone());
        match there {
            Some(root) => {
                let poll = Self::watch_there(root, path.clone(), asked, window, cx);
                if let Some(remote) = self.remote.as_mut() {
                    remote.stamp = stamp;
                    remote._poll = poll;
                }
            }
            None => {
                self.edit = Some(Editing {
                    saved: editor.read(cx).text().clone(),
                    dirty: stamp.is_none(),
                    stamp,
                    saving: false,
                    just_saved: false,
                    banner: None,
                    _changes: cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.refresh_dirty(cx);
                            this.schedule_preview(cx);
                        }
                    }),
                    _poll: Self::watch(path.clone(), asked, window, cx),
                    _flash: Task::ready(()),
                });
            }
        }
        let there = self
            .remote
            .as_ref()
            .and_then(|remote| remote.root.machine())
            .map(|machine| SharedString::from(machine.name().to_string()));
        let has_images = there.is_some() && has_images(editor.read(cx).text());
        self.markdown = preview.map(|preview| Markdown {
            mode: MdMode::last(),
            preview,
            dir: path.parent().unwrap_or(Path::new("")).into(),
            images: Arc::default(),
            there,
            has_images,
            diagrams,
            mdx: path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mdx")),
            mirrored: None,
            restore: Rc::default(),
            measured_at: Rc::default(),
            _debounce: Task::ready(()),
            _scroll: cx.observe(&editor, |this, _, cx| this.mirror_scroll(cx)),
            _focus: cx.on_focus(&self.focus, window, |this, window, cx| {
                this.focus_body(window, cx)
            }),
            diagram_blocks,
            // The renderer installed (or failed): draw, or say why.
            _renderer: cx.observe_global::<mermaid::RendererState>(|this, cx| {
                this.sync_preview(cx);
                cx.notify();
            }),
        });
        self.body = Body::Code(editor);
        self.draw_diagrams(drawing, cx);
    }

    // Bind ⌘S (Ctrl+S elsewhere) to saving the focused file pane.
    crate::app::shortcuts::define_shortcuts! {
        bind_keys, shortcut_catalog;
        ("File editor", "Save file", if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" }, Save, Some(CONTEXT)),
    }

    /// Show `git diff HEAD -- path` for a file in the repository at `root`
    /// (`path` may be absolute or relative to `root`). Untracked files show
    /// whole as added.
    pub fn diff(root: PathBuf, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::patch_view(Folder::here(root), path, None, window, cx)
    }

    /// Show what `commit` changed in a file, against `parent` (its first
    /// parent; `None` for a root commit).
    pub fn commit_diff(
        root: PathBuf,
        path: PathBuf,
        commit: String,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::patch_view(Folder::here(root), path, Some((commit, parent)), window, cx)
    }

    /// A file's diff in `root`, a repository on another machine: its
    /// changes against HEAD (`commit: None`) or what a commit changed
    /// against its first parent, read there by its git. `path` is relative
    /// to `root`. Read-only like every diff, and nothing of it is read from
    /// or opened on this computer: its path there isn't one here.
    pub fn machine_diff(
        root: Folder,
        path: String,
        commit: Option<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::patch_view(root, PathBuf::from(path), commit, window, cx)
    }

    /// The folder on another machine a diff reads, or another machine's
    /// file was opened from; `None` for a file or a diff of this computer's.
    pub fn machine_folder(&self) -> Option<&Folder> {
        self.patch
            .as_ref()
            .map(|patch| &patch.root)
            .filter(|root| root.is_remote())
            .or(self.remote.as_ref().map(|remote| &remote.root))
    }

    fn patch_view(
        root: Folder,
        path: PathBuf,
        commit: Option<(String, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let abs = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        let rel_text = relative_text(&root, &abs);
        let crumbs = crumbs(&rel_text);
        let short = commit
            .as_ref()
            .map(|(hash, _)| hash.get(..7).unwrap_or(hash).to_string());
        let mut this = Self {
            meta: Meta {
                language: content_language(&abs).1,
                // Another machine's file isn't on this disk.
                size: (!root.is_remote())
                    .then(|| std::fs::metadata(&abs).ok().map(|m| m.len()))
                    .flatten(),
                ..Meta::default()
            },
            path: abs,
            crumbs,
            diff: true,
            patch: Some(PatchSource {
                root,
                rel: rel_text,
                commit,
            }),
            commit: short,
            body: Body::Loading,
            edit: None,
            markdown: None,
            focus: cx.focus_handle(),
            header_width: Rc::default(),
            diff_mode: DiffMode::Unified,
            diff_wrap: None,
            remote: None,
        };
        this.load_diff(false, window, cx);
        this
    }

    /// Run git and parse its patch off the UI thread, then show it; `asked`
    /// once the user chose to load it past its soft size limit.
    fn load_diff(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.patch.clone() else {
            return;
        };
        let abs = self.path.clone();
        self.body = Body::Loading;
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let PatchSource { root, rel, commit } = source;
                    let patch = match commit {
                        Some((hash, parent)) => {
                            load_commit_patch(&root, &abs, &rel, &hash, parent.as_deref(), asked)
                        }
                        None => load_patch(&root, &abs, &rel, asked),
                    }?;
                    Ok((parse_patch(&patch)?, patch.len() as u64))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let focused = this.focus.contains_focused(window, cx);
                this.install_patch(loaded, cx);
                if asked {
                    this.refocus(focused, window, cx);
                }
            });
        })
        .detach();
    }

    /// Over a soft size limit, the notice's button: load it all the same.
    fn load_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.diff {
            self.load_diff(true, window, cx);
        } else if self.remote.is_some() {
            self.load_there(true, window, cx);
        } else {
            self.load_file_anyway(window, cx);
        }
        cx.notify();
    }

    /// The tab title: the file name, marked for diffs and unsaved edits.
    pub fn title(&self) -> SharedString {
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string());
        if let Some(short) = &self.commit {
            format!("{name} · {short}").into()
        } else if self.diff {
            format!("{name} · diff").into()
        } else if self.edit.as_ref().is_some_and(|e| e.dirty) {
            format!("{name} •").into()
        } else {
            name.into()
        }
    }

    /// Put the cursor at the start of `line` (1-based), scrolled into view.
    pub fn go_to_line(&mut self, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Body::Code(editor) = &self.body {
            let row = line.saturating_sub(1);
            editor.update(cx, |state, cx| {
                state.set_cursor_position(
                    gpui_kit::component::input::Position::new(row, 0),
                    window,
                    cx,
                )
            });
        }
    }

    /// Edits not yet written to disk; closing the pane would lose them.
    pub fn has_unsaved(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e.dirty)
    }

    /// How a diff shows its sides (see [`Self::set_diff_mode`]).
    pub fn diff_mode(&self) -> DiffMode {
        self.diff_mode
    }

    /// Show a diff's sides apart (Split) or in one column (Unified).
    pub fn set_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.diff_mode = mode;
        if let Body::Diff(state) = &self.body {
            state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        cx.notify();
    }

    /// Whether long diff lines wrap (see `diff_wrap`).
    fn diff_wraps(&self) -> bool {
        self.diff_wrap.unwrap_or(self.diff_mode == DiffMode::Split)
    }

    /// Show a parsed patch of `size` bytes, without syntax colors when it's
    /// too large for them, or the notice that took its place.
    fn install_patch(&mut self, loaded: Result<(DiffFile, u64), Notice>, cx: &mut Context<Self>) {
        match loaded {
            Ok((file, size)) => {
                self.meta.change = Some((file.status(), file.additions(), file.deletions()));
                self.meta.plain = !preview::colors(size);
                let file = if self.meta.plain {
                    file.with_language("text")
                } else {
                    file
                };
                let mode = self.diff_mode;
                self.body = Body::Diff(cx.new(|cx| DiffState::new([file], cx).with_mode(mode)));
            }
            Err(notice) => self.show_notice(notice, cx),
        }
        cx.notify();
    }

    /// Check the file for outside writes while the window is in front: a
    /// cheap stat off the UI thread, and a read only when it changed. Panes
    /// without focus (maybe not even on screen) are checked less often.
    /// `asked` reads past the soft size limit, as the file was first loaded.
    fn watch(path: PathBuf, asked: bool, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let mut checked = Instant::now();
            loop {
                cx.background_executor().timer(POLL).await;
                crate::shared::diagnostics::tick();
                let Ok(due) = this.update_in(cx, |this, window, cx| {
                    let every = if this.focus.contains_focused(window, cx) {
                        POLL
                    } else {
                        POLL_UNFOCUSED
                    };
                    window.is_window_active()
                        && checked.elapsed() >= every
                        && this.edit.as_ref().is_some_and(|e| !e.saving)
                }) else {
                    break;
                };
                if !due {
                    continue;
                }
                checked = Instant::now();
                let job_path = path.clone();
                let stamp = cx
                    .background_executor()
                    .spawn(async move { stamp_of(&job_path) })
                    .await;
                let Ok(changed) = this.update(cx, |this, _| {
                    this.edit
                        .as_ref()
                        .is_some_and(|e| !e.saving && e.stamp != stamp)
                }) else {
                    break;
                };
                if !changed {
                    continue;
                }
                let job_path = path.clone();
                let disk = cx
                    .background_executor()
                    .spawn(async move { stamp.map(|_| read_text(&job_path, asked)) })
                    .await;
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_disk_change(stamp, disk, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Apply an outside write: `disk` is `None` when the file is gone, and a
    /// notice when it can no longer be shown as text (the buffer is kept).
    fn on_disk_change(
        &mut self,
        stamp: Option<Stamp>,
        disk: Option<Result<(String, u64), Notice>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Body::Code(editor), Some(edit)) = (&self.body, self.edit.as_mut()) else {
            return;
        };
        // A save started meanwhile: its own stamp wins.
        if edit.saving {
            return;
        }
        edit.stamp = stamp;
        match disk {
            None => edit.banner = Some(Banner::Deleted),
            Some(Err(_)) => {}
            Some(Ok((text, size))) => {
                self.meta.size = Some(size);
                if matches!(edit.banner, Some(Banner::Deleted | Banner::Conflict(_))) {
                    edit.banner = None;
                }
                let buffer = editor.read(cx).text();
                match outside_write(&text, &edit.saved, buffer) {
                    Outside::Same => {}
                    Outside::Adopt => edit.saved = buffer.clone(),
                    Outside::Reload => {
                        replace_buffer(editor, text, window, cx);
                        edit.saved = editor.read(cx).text().clone();
                    }
                    Outside::Conflict => edit.banner = Some(Banner::Conflict(text)),
                }
            }
        }
        self.refresh_dirty(cx);
        self.schedule_preview(cx);
    }

    /// Check another machine's file for writes there while the window is in
    /// front, as [`Self::watch`] checks one here: its stamp read there, and
    /// its text only when it changed. Shown read-only, it simply follows.
    fn watch_there(
        root: Folder,
        path: PathBuf,
        asked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let mut checked = Instant::now();
            loop {
                cx.background_executor().timer(POLL).await;
                crate::shared::diagnostics::tick();
                let Ok(due) = this.update_in(cx, |this, window, cx| {
                    let every = if this.focus.contains_focused(window, cx) {
                        POLL
                    } else {
                        POLL_UNFOCUSED
                    };
                    window.is_window_active() && checked.elapsed() >= every
                }) else {
                    break;
                };
                if !due {
                    continue;
                }
                checked = Instant::now();
                let (job_root, job_path) = (root.clone(), path.clone());
                let stamp = cx
                    .background_executor()
                    .spawn(async move { stamp_there(&job_root, &job_path) })
                    .await;
                let Ok(changed) = this.update(cx, |this, _| this.stale_there(stamp)) else {
                    break;
                };
                let (true, Some(stamp)) = (changed, stamp) else {
                    continue;
                };
                let (job_root, job_path) = (root.clone(), path.clone());
                let read = cx
                    .background_executor()
                    .spawn(async move { read_there(&job_root, &job_path, asked) })
                    .await;
                if this
                    .update_in(cx, |this, window, cx| {
                        this.changed_there(stamp, read, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Whether another machine's file shown here was written there since
    /// it was last read: its `stamp` there differs (`None`: it couldn't be
    /// read, so nothing is known).
    fn stale_there(&self, stamp: Option<Stamp>) -> bool {
        stamp.is_some() && self.remote.as_ref().is_some_and(|r| r.stamp != stamp)
    }

    /// Another machine's file changed there, to `stamp`: show it as it is
    /// now. One that can no longer be read or shown as text keeps what was
    /// shown, and isn't read again until it changes again.
    fn changed_there(
        &mut self,
        stamp: Stamp,
        read: Result<(String, u64, Stamp), Notice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(remote) = self.remote.as_mut() {
            remote.stamp = Some(stamp);
        }
        let (Body::Code(editor), Ok((text, size, stamp))) = (&self.body, read) else {
            return;
        };
        if let Some(remote) = self.remote.as_mut() {
            remote.stamp = Some(stamp);
        }
        self.meta.size = Some(size);
        replace_buffer(editor, text, window, cx);
        self.meta.lines = Some(rope_lines(editor.read(cx).text()));
        self.schedule_preview(cx);
        cx.notify();
    }

    /// Recompute the dirty flag and line count from the buffer.
    fn refresh_dirty(&mut self, cx: &mut Context<Self>) {
        let (Body::Code(editor), Some(edit)) = (&self.body, self.edit.as_mut()) else {
            return;
        };
        let buffer = editor.read(cx).text();
        edit.dirty = edit.stamp.is_none() || *buffer != edit.saved;
        self.meta.lines = Some(rope_lines(buffer));
        cx.notify();
    }

    /// Write the buffer to disk off the UI thread.
    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        let (Body::Code(editor), Some(edit)) = (&self.body, self.edit.as_mut()) else {
            return;
        };
        if edit.saving || !edit.dirty {
            return;
        }
        // Saving answers every banner: it keeps these edits over the disk.
        edit.banner = None;
        edit.saving = true;
        let text = editor.read(cx).text().clone();
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let job_text = text.clone();
            let result = cx
                .background_executor()
                .spawn(async move { save_rope(&path, &job_text) })
                .await;
            let _ = this.update(cx, |this, cx| this.finish_save(text, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_save(
        &mut self,
        text: Rope,
        result: io::Result<Option<Stamp>>,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        edit.saving = false;
        match result {
            Ok(stamp) => {
                self.meta.size = Some(text.len() as u64);
                edit.saved = text;
                edit.stamp = stamp;
                edit.just_saved = true;
                edit._flash = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SAVED_FLASH).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(edit) = this.edit.as_mut() {
                            edit.just_saved = false;
                        }
                        cx.notify();
                    });
                });
            }
            Err(err) => {
                edit.just_saved = false;
                edit.banner = Some(Banner::SaveFailed(err.to_string().into()));
            }
        }
        self.refresh_dirty(cx);
    }

    /// Conflict banner: drop the edits for the file on disk.
    fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Body::Code(editor), Some(edit)) = (&self.body, self.edit.as_mut()) else {
            return;
        };
        let Some(Banner::Conflict(text)) = edit.banner.take() else {
            return;
        };
        replace_buffer(editor, text, window, cx);
        edit.saved = editor.read(cx).text().clone();
        self.refresh_dirty(cx);
        self.schedule_preview(cx);
    }

    /// Conflict banner: keep editing; the disk text becomes the baseline, so
    /// the buffer stays dirty until saved over it.
    fn keep_mine(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        if let Some(Banner::Conflict(text)) = edit.banner.take() {
            edit.saved = Rope::from(text.as_str());
        }
        self.refresh_dirty(cx);
    }

    fn dismiss_banner(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut() {
            edit.banner = None;
        }
        cx.notify();
    }

    /// Re-render the preview once typing pauses; nothing while it is hidden.
    fn schedule_preview(&mut self, cx: &mut Context<Self>) {
        let Some(md) = self.markdown.as_mut().filter(|m| m.mode != MdMode::Edit) else {
            return;
        };
        md._debounce = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.sync_preview(cx));
        });
    }

    /// Hand the buffer, unsaved edits included, to the preview.
    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let (Body::Code(editor), Some(md)) = (&self.body, self.markdown.as_mut()) else {
            return;
        };
        let text = editor.read(cx).text().to_string();
        let prepared =
            md.diagrams
                .prepare(&text, mermaid::dark(cx), mermaid::ready_cli(cx).as_ref());
        md.diagram_blocks = prepared.blocks;
        md.has_images = md.there.is_some() && has_images(editor.read(cx).text());
        let list = md.preview.read(cx).list_state().clone();
        md.restore
            .set(Some((list.logical_scroll_top(), list.item_count())));
        md.preview
            .update(cx, |state, cx| state.set_text(&prepared.text, cx));
        self.draw_diagrams(prepared.jobs, cx);
    }

    /// Draw `jobs` off the UI thread, then show them.
    fn draw_diagrams(&mut self, jobs: Vec<mermaid::Job>, cx: &mut Context<Self>) {
        let Some(diagrams) = self.markdown.as_ref().map(|md| md.diagrams.clone()) else {
            return;
        };
        if jobs.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_executor()
                .spawn(async move {
                    for job in &jobs {
                        diagrams.finish(job, mermaid::draw(job));
                    }
                })
                .await;
            let () = drawn;
            let _ = this.update(cx, |this, cx| this.sync_preview(cx));
        })
        .detach();
    }

    fn set_mode(&mut self, mode: MdMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(md) = self.markdown.as_mut() else {
            return;
        };
        LAST_MD_MODE.store(mode.index() as u8, Ordering::Relaxed);
        if md.mode == mode {
            return;
        }
        md.mode = mode;
        md.mirrored = None;
        if mode != MdMode::Edit {
            self.sync_preview(cx);
        }
        self.focus_body(window, cx);
        cx.notify();
    }

    /// Focus what takes keys in the current mode: the editor, or the pane
    /// itself while only the preview shows, so ⌘S still reaches it.
    fn focus_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.body, self.markdown.as_ref()) {
            (Body::Code(editor), Some(md)) if md.mode != MdMode::Preview => {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            _ => self.focus.focus(window, cx),
        }
    }

    /// Split mode: scroll the preview to the same share of the document as
    /// the editor. One way: the preview still scrolls on its own, until the
    /// editor next moves.
    fn mirror_scroll(&mut self, cx: &mut Context<Self>) {
        let (Body::Code(editor), Some(md)) = (&self.body, self.markdown.as_mut()) else {
            return;
        };
        if md.mode != MdMode::Split {
            return;
        }
        let state = editor.read(cx);
        let top = -state.scroll_offset().y;
        if md.mirrored == Some(top) {
            return;
        }
        let (Some(line), Some(rows)) = (state.line_height(), state.visible_row_range()) else {
            return;
        };
        let share = scroll_share(
            f32::from(top) / f32::from(line),
            rope_lines(state.text()),
            rows.len(),
        );
        let list = md.preview.read(cx).list_state().clone();
        let max = list.max_offset_for_scrollbar().y;
        // Not laid out yet: try again on the editor's next update.
        if max <= px(0.) {
            return;
        }
        md.mirrored = Some(top);
        list.set_offset_from_scrollbar(point(px(0.), -(max * share)));
        md.preview.update(cx, |_, cx| cx.notify());
    }

    /// The rendered buffer, scrolling on its own.
    /// Links to another Markdown file open in this pane: `pane` is this
    /// view, focused first so the action reaches the workspace through it.
    fn render_preview(md: &Markdown, pane: &(FocusHandle, EntityId), cx: &App) -> Div {
        let restore = md.restore.clone();
        let measured_at = md.measured_at.clone();
        let list = md.preview.read(cx).list_state().clone();
        let image_dir = md.dir.clone();
        let images = md.images.clone();
        let diagrams = md.diagrams.clone();
        let link_dir = md.dir.clone();
        // Another machine's file: its folder there isn't one here.
        let here = md.there.is_none();
        // Front matter (title, owner, sources…) shows as a small description
        // list instead of a run-on paragraph.
        let view = TextView::new(&md.preview)
            .markdown_extensions(MarkdownExtensions::default().frontmatter())
            .plugin(FrontmatterPlugin::new())
            .scrollable(true)
            .selectable(true)
            .stream_fade(false)
            .image_source(move |uri| {
                diagrams.image(uri).unwrap_or_else(|| {
                    if here {
                        image_source(&image_dir, &images, uri)
                    } else {
                        image_there(&images, uri)
                    }
                })
            })
            .on_link_click({
                let (focus, pane) = pane.clone();
                move |url, _, window, cx| {
                    if here {
                        open_link(&link_dir, url, &focus, pane, window, cx)
                    } else if local_target(&link_dir, url).is_none() {
                        cx.open_url(url.trim())
                    }
                }
            });
        let view = if md.mdx { view.markdown_mdx() } else { view };
        div()
            .relative()
            .size_full()
            .text_size(rems(14. / 16.))
            .text_color(ui::fg())
            // Ahead of the text in prepaint order: it runs once a re-parse
            // has reset the list, or the interface size has changed, and
            // before the list lays out again.
            .child(
                canvas(
                    move |_, window, _| {
                        let rem = window.rem_size();
                        if measured_at.replace(Some(rem)).is_some_and(|was| was != rem) {
                            list.remeasure();
                        }
                        restore_scroll(&restore, &list)
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(diagram_banner(md, cx), |d, banner| d.child(banner))
            .when_some(md.there.as_ref().filter(|_| md.has_images), |d, machine| {
                d.child(
                    div()
                        .mx_6()
                        .mt_3()
                        .text_size(rems(12. / 16.))
                        .text_color(ui::muted())
                        .child(
                            language::text(cx, "files.viewer.remote_images").replace("{}", machine),
                        ),
                )
            })
            .child(view.px_6().py_4())
    }

    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, tint) = file_icon(&self.crumbs.1);
        let mut facts = Vec::new();
        if let Some(size) = self.meta.size {
            facts.push(human_size(size));
        }
        if let Some(lines) = self.meta.lines {
            let unit = language::text(
                cx,
                if lines == 1 {
                    "files.viewer.line_one"
                } else {
                    "files.viewer.line_other"
                },
            );
            facts.push(format!("{lines} {unit}"));
        }
        let facts = facts.join(" · ");

        // Work in logical units at 100% interface size. The fixed actions
        // get their own budget before the mode selector and metadata.
        let chars = |s: &str| s.chars().count() as f32;
        let unit = f32::from(rems(1. / 16.).to_pixels(window.rem_size()));
        let available = self.header_width.get() / unit;
        let edit = self.edit.as_ref();
        let dirty = edit.is_some_and(|e| e.dirty);
        let saving = edit.is_some_and(|e| e.saving);
        let just_saved = edit.is_some_and(|e| e.just_saved) && !dirty;
        let mode = self.markdown.as_ref().map(|m| m.mode);
        let diff_mode = matches!(self.body, Body::Diff(_)).then_some(self.diff_mode);
        let toggle_labels: &[&str] = match (mode, diff_mode) {
            (Some(_), _) => &MdMode::LABELS,
            (None, Some(_)) => &DIFF_LABELS,
            (None, None) => &[],
        };
        let has_mode = !toggle_labels.is_empty();
        // Include conservative room for xsmall buttons and their gaps.
        // The compact mode menu and diff wrapping control remain usable.
        let action_count = 2
            + usize::from(edit.is_some())
            + usize::from(has_mode)
            + usize::from(diff_mode.is_some());
        let reserved = 32. + 8. + action_count as f32 * 32.;
        let stacked = needs_action_row(available, reserved, 56.);
        let name_width =
            (chars(&self.crumbs.1) * 7.6).max(56.) + 22. + if dirty { 13. } else { 0. };
        let mut budget = HeaderBudget::new(available, reserved + name_width);
        let full_mode_width = toggle_labels
            .iter()
            .map(|label| chars(label) * 7.5 + 24.)
            .sum::<f32>()
            + 14.;
        let full_mode = has_mode && !stacked && budget.take((full_mode_width - 28.).max(0.));
        // The chip: the language's own name, else the app's text for plain
        // text (no language claims the file, or it is over the color limit).
        let plain_text = language::text(cx, "files.viewer.plain_text");
        let language_chip = self
            .meta
            .language
            .filter(|_| !self.meta.plain)
            .map(str::to_string);
        let plain_chip = language_chip.is_none();
        let chip_label = language_chip.unwrap_or_else(|| plain_text.clone());
        let colors_off = format!(
            "{} {}",
            language::text(cx, "files.viewer.colors_off"),
            human_size(preview::COLOR_LIMIT)
        );
        let saved = language::text(cx, "files.viewer.saved");
        let save_label = language::text(cx, "files.viewer.save");
        let wrap_off = language::text(cx, "files.viewer.wrap_off");
        let wrap_on = language::text(cx, "files.viewer.wrap_on");
        let show_saved = !stacked && just_saved && budget.take(66.);
        let change_label = self
            .meta
            .change
            .map(|(status, ..)| language::text(cx, status_key(status)));
        let show_change = !stacked
            && self.meta.change.is_some_and(|(_, added, removed)| {
                let counts = format!("+{added} −{removed}");
                let label = change_label.as_deref().unwrap_or_default();
                budget.take(chars(&counts) * 7. + chars(label) * 6. + 42.)
            });
        // Another machine's file says it is read-only, and why.
        let read_only = self
            .remote
            .as_ref()
            .and_then(|remote| remote.root.machine())
            .map(|machine| crate::features::remote::read_only(machine.name(), cx));
        let read_only_label = language::text(cx, "files.viewer.read_only");
        let show_read_only =
            read_only.is_some() && !stacked && budget.take(chars(&read_only_label) * 6. + 24.);
        let show_language = !stacked && budget.take(chars(&chip_label) * 6. + 24.);
        let show_facts = !stacked && !facts.is_empty() && budget.take(chars(&facts) * 6.6 + 8.);
        let show_prefix = !stacked && budget.take((chars(&self.crumbs.0) * 6.8).min(90.) + 8.);
        // The keys bound to Save right now, as the hint and tooltip name them.
        let save_keys = ui::action_keys(&Save, Some(CONTEXT), cx);
        let show_hint = !stacked
            && dirty
            && save_keys
                .as_ref()
                .is_some_and(|keys| budget.take(chars(keys) * 7. + 8.));

        let path = self.path.clone();
        let width = self.header_width.clone();
        let view = cx.entity_id();
        let title = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .overflow_hidden()
            .child(Icon::new(icon).small().text_color(tint))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(show_prefix, |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .max_w(rems(90. / 16.))
                                .truncate()
                                .text_size(rems(12.5 / 16.))
                                .text_color(ui::faint())
                                .child(self.crumbs.0.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("file-view-name")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(13. / 16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::fg())
                            .tooltip({
                                let full_path = self.path.display().to_string();
                                move |window, cx| ui::tooltip(full_path.clone()).build(window, cx)
                            })
                            .child(self.crumbs.1.clone()),
                    )
                    .when(dirty, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .ml_1p5()
                                .size(rems(7. / 16.))
                                .rounded_full()
                                .bg(ui::accent()),
                        )
                    }),
            )
            .when_some(
                self.meta.change.filter(|_| show_change),
                |d, (status, added, removed)| {
                    d.child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.5))
                            .when(added > 0, |d| {
                                d.child(div().text_color(ui::success()).child(format!("+{added}")))
                            })
                            .when(removed > 0, |d| {
                                d.child(div().text_color(ui::danger()).child(format!("−{removed}")))
                            }),
                    )
                    .child(
                        ui::chip(language::text(cx, status_key(status)), status_tint(status))
                            .flex_none(),
                    )
                },
            )
            .when(show_facts, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(rems(12. / 16.))
                        .text_color(ui::muted())
                        .child(facts),
                )
            })
            .when_some(read_only.filter(|_| show_read_only), |d, why| {
                d.child(
                    ui::chip(read_only_label.clone(), ui::muted())
                        .id("file-view-read-only")
                        .flex_none()
                        .tooltip(move |window, cx| ui::tooltip(why.clone()).build(window, cx)),
                )
            })
            .when(show_language && !plain_chip, |d| {
                d.child(ui::chip(chip_label.clone(), ui::info()).flex_none())
            })
            .when(show_language && plain_chip, |d| {
                d.child(
                    ui::chip(plain_text.clone(), ui::muted())
                        .id("file-view-plain")
                        .flex_none()
                        .tooltip(move |window, cx| {
                            ui::tooltip(colors_off.clone()).build(window, cx)
                        }),
                )
            })
            .when(show_saved, |d| {
                d.child(ui::appear(
                    "file-view-saved",
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .text_size(rems(12. / 16.))
                        .text_color(ui::success())
                        .child(Icon::new(IconName::Check).xsmall())
                        .child(saved.clone()),
                ))
            })
            .when_some(save_keys.filter(|_| show_hint), |d, keys| {
                d.child(
                    div()
                        .flex_none()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(11.5))
                        .text_color(ui::faint())
                        .child(keys),
                )
            });

        let actions = ui::header_actions()
            .when_some(mode, |d, mode| {
                let view = cx.entity().downgrade();
                d.child(ui::adaptive_segmented(
                    "file-view-mode",
                    &MdMode::LABELS,
                    Some(mode.index()),
                    !full_mode,
                    move |ix, window, cx| {
                        if let Some(&mode) = MdMode::ALL.get(*ix) {
                            let _ = view.update(cx, |this, cx| this.set_mode(mode, window, cx));
                        }
                    },
                ))
            })
            .when_some(diff_mode, |d, current| {
                let view = cx.entity().downgrade();
                d.child(ui::adaptive_segmented(
                    "file-view-diff-mode",
                    &DIFF_LABELS,
                    DIFF_MODES.iter().position(|m| *m == current),
                    !full_mode,
                    move |ix, _, cx| {
                        if let Some(&mode) = DIFF_MODES.get(*ix) {
                            let _ = view.update(cx, |this, cx| this.set_diff_mode(mode, cx));
                        }
                    },
                ))
            })
            .when(diff_mode.is_some(), |d| {
                let wraps = self.diff_wraps();
                d.child(
                    ActionButton::new("file-view-diff-wrap")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::TextWrap))
                        .selected(wraps)
                        .tooltip(if wraps {
                            wrap_off.clone()
                        } else {
                            wrap_on.clone()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.diff_wrap = Some(!wraps);
                            cx.notify();
                        })),
                )
            })
            .when(edit.is_some(), |d| {
                d.child(
                    ActionButton::new("file-view-save")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Save))
                        .tooltip(ui::with_action_keys(&save_label, &Save, Some(CONTEXT), cx))
                        .loading(saving)
                        .disabled(!dirty || saving)
                        .on_click(cx.listener(|this, _, window, cx| this.save(&Save, window, cx))),
                )
            })
            // Another machine's file isn't one here to open.
            .when(self.machine_folder().is_none(), |d| {
                d.child(
                    ActionButton::new("file-view-reveal")
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::ExternalLink))
                        .tooltip(language::text(cx, "files.viewer.open_default"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&path))),
                )
            })
            .child({
                let view = cx.entity_id();
                ActionButton::new("file-view-close")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .tooltip(language::text(cx, "files.viewer.close_pane"))
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(CloseViewer { pane: view }), cx)
                    })
            });

        // Measure the entire header, not a child whose width changes as
        // controls are compacted. The action group is never inside a clip.
        v_flex()
            .relative()
            .flex_none()
            .w_full()
            .min_w_0()
            .px_4()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let w = f32::from(bounds.size.width);
                        if (w - width.get()).abs() > 1. {
                            width.set(w);
                            cx.notify(view);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(if stacked {
                v_flex()
                    .gap_1()
                    .py_1()
                    .child(title.flex_none().w_full())
                    .child(actions.w_full().flex_wrap().justify_end())
                    .into_any_element()
            } else {
                h_flex()
                    .h(rems(38. / 16.))
                    .gap_2()
                    .child(title)
                    .child(actions)
                    .into_any_element()
            })
    }

    /// The outside-write or save-error notice above the buffer, tinted, with
    /// its answers.
    fn render_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let banner = self.edit.as_ref()?.banner.as_ref()?;
        let action = |id: &'static str, label: String, tooltip: String| {
            ActionButton::new(id)
                .secondary()
                .xsmall()
                .label(label)
                .tooltip(tooltip)
        };
        let (tint, icon, title, detail, actions): (_, _, _, String, Vec<ActionButton>) =
            match banner {
                Banner::Conflict(_) => (
                    ui::warning(),
                    IconName::TriangleAlert,
                    language::text(cx, "files.viewer.banner.changed"),
                    language::text(cx, "files.viewer.banner.changed_why"),
                    vec![
                        action(
                            "file-view-reload",
                            language::text(cx, "files.viewer.banner.reload"),
                            language::text(cx, "files.viewer.banner.reload_why"),
                        )
                        .primary()
                        .icon(Icon::new(IconName::RefreshCw))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.reload_from_disk(window, cx)),
                        ),
                        action(
                            "file-view-keep",
                            language::text(cx, "files.viewer.banner.keep"),
                            language::text(cx, "files.viewer.banner.keep_why"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.keep_mine(cx))),
                    ],
                ),
                Banner::Deleted => {
                    let save = language::text(cx, "files.viewer.banner.deleted_save");
                    let rest = language::text(cx, "files.viewer.banner.deleted_why");
                    (
                        ui::warning(),
                        IconName::TriangleAlert,
                        language::text(cx, "files.viewer.banner.deleted"),
                        match ui::action_keys(&Save, Some(CONTEXT), cx) {
                            Some(keys) => format!("{save} ({keys}) {rest}"),
                            None => format!("{save} {rest}"),
                        },
                        vec![
                            action(
                                "file-view-dismiss",
                                language::text(cx, "files.viewer.banner.dismiss"),
                                language::text(cx, "files.viewer.banner.dismiss_why"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_banner(cx))),
                        ],
                    )
                }
                Banner::SaveFailed(err) => (
                    ui::danger(),
                    IconName::CircleAlert,
                    language::text(cx, "files.viewer.banner.save_failed"),
                    err.to_string(),
                    vec![
                        action(
                            "file-view-dismiss",
                            language::text(cx, "files.viewer.banner.dismiss"),
                            language::text(cx, "files.viewer.banner.dismiss_why"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_banner(cx))),
                    ],
                ),
            };
        Some(
            h_flex()
                .flex_none()
                .mx_3()
                .mb_2()
                .px_3()
                .py_1p5()
                .gap_2()
                .rounded_lg()
                .bg(tint.opacity(0.10))
                .child(Icon::new(icon).small().text_color(tint))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .text_size(rems(12.5 / 16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(title),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(rems(12. / 16.))
                                .text_color(ui::muted())
                                .child(detail),
                        ),
                )
                .children(actions),
        )
    }
}

impl Focusable for FileView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.body {
            // The pane itself, so the mode decides where focus lands.
            Body::Code(_) if self.markdown.is_some() => self.focus.clone(),
            Body::Code(editor) => editor.focus_handle(cx),
            Body::Diff(state) => state.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = (self.focus.clone(), cx.entity_id());
        let body = match &self.body {
            Body::Loading => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(Spinner::new().small().color(ui::muted()))
                .into_any_element(),
            Body::Code(editor) => {
                let read_only = self.remote.is_some();
                let code = || {
                    Editor::new(editor)
                        .readonly(read_only)
                        .appearance(false)
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(12.5))
                        .size_full()
                };
                match self.markdown.as_ref() {
                    Some(md) if md.mode == MdMode::Preview => {
                        Self::render_preview(md, &pane, cx).into_any_element()
                    }
                    // Editor left, preview right on an inset tint, kept off
                    // the pane's edges.
                    Some(md) if md.mode == MdMode::Split => h_flex()
                        .size_full()
                        .gap_2()
                        .child(div().flex_1().min_w_0().h_full().child(code()))
                        .child(
                            div().flex_1().min_w_0().h_full().pr_2().pb_2().child(
                                Self::render_preview(md, &pane, cx)
                                    .rounded_xl()
                                    .bg(ui::surface())
                                    .overflow_hidden(),
                            ),
                        )
                        .into_any_element(),
                    _ => code().into_any_element(),
                }
            }
            Body::Diff(state) => Diff::new(state)
                .header_visible(false)
                .hover_highlight(DiffHoverHighlight::Line)
                // Side by side, each side wraps to its half of the pane:
                // unwrapped, the widest line sets both columns and pushes
                // the new side out of view.
                .soft_wrap(self.diff_wraps())
                .size_full()
                .into_any_element(),
            Body::Notice {
                icon,
                title,
                detail,
                load_anyway,
            } => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p_6()
                .child(ui::appear(
                    "file-view-notice",
                    ui::card()
                        .items_center()
                        .gap_2()
                        .px_6()
                        .py_5()
                        .max_w(rems(420. / 16.))
                        .child(Icon::new(*icon).text_color(ui::faint()))
                        .child(
                            div()
                                .text_size(rems(14. / 16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ui::fg())
                                .child(title.clone()),
                        )
                        .child(
                            div()
                                .text_size(rems(12. / 16.))
                                .text_color(ui::muted())
                                .text_center()
                                .child(detail.clone()),
                        )
                        .when(*load_anyway, |d| {
                            d.child(
                                div().mt_1().child(
                                    ActionButton::new("file-view-load-anyway")
                                        .small()
                                        .outline()
                                        .label(language::text(cx, "files.viewer.load_anyway"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.load_anyway(window, cx)
                                        })),
                                ),
                            )
                        }),
                ))
                .into_any_element(),
        };
        let banner = self.render_banner(cx);
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::save))
            .size_full()
            .min_h_0()
            .child(self.render_header(window, cx))
            .when_some(banner, |d, banner| {
                d.child(ui::appear("file-view-banner", banner))
            })
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
    }
}

/// Why a file or diff shows a notice instead of content.
#[derive(Debug, Clone, PartialEq)]
struct Notice {
    icon: IconName,
    /// The text key of its title.
    title: &'static str,
    detail: Detail,
    size: Option<u64>,
    /// Over a soft size limit: the notice offers to load it anyway.
    load_anyway: bool,
}

/// What a notice says under its title.
#[derive(Debug, Clone, PartialEq)]
enum Detail {
    /// The app's text for a key.
    Key(&'static str),
    /// Text already formatted: a path, an OS error.
    Text(String),
    /// Over a size limit: `before` and `after` hold the limit in the
    /// sentence, in the interface language.
    TooLarge {
        before: &'static str,
        after: &'static str,
        limit: u64,
    },
}

impl Notice {
    fn new(icon: IconName, title: &'static str, detail: Detail) -> Self {
        Self {
            icon,
            title,
            detail,
            size: None,
            load_anyway: false,
        }
    }

    /// Content of `size` bytes didn't load: over `limits`' soft one (its
    /// `before`/`after` name which limit: preview, diff) it can still be asked
    /// for; over the hard one it can't.
    fn too_large(
        title: &'static str,
        before: &'static str,
        after: &'static str,
        size: u64,
        limits: Limits,
        fit: Fit,
    ) -> Self {
        let soft = fit == Fit::Ask;
        // Over the hard one there is no kind to name: the sentence only says
        // how many bytes the app loads at most.
        let (before, after) = if soft {
            (before, after)
        } else {
            (
                "files.viewer.notice.over_hard_before",
                "files.viewer.notice.over_hard_after",
            )
        };
        Self {
            size: Some(size),
            load_anyway: soft,
            ..Self::new(
                IconName::TriangleAlert,
                title,
                Detail::TooLarge {
                    before,
                    after,
                    limit: if soft { limits.soft } else { limits.hard },
                },
            )
        }
    }
}

/// The file as text with its size, or the reason it cannot be previewed;
/// `asked` reads it past its soft size limit.
fn read_text(path: &Path, asked: bool) -> Result<(String, u64), Notice> {
    let unreadable = |e: std::io::Error| {
        Notice::new(
            IconName::CircleAlert,
            "files.viewer.notice.unreadable",
            Detail::Text(e.to_string()),
        )
    };
    let meta = std::fs::metadata(path).map_err(unreadable)?;
    if meta.is_dir() {
        return Err(Notice::new(
            IconName::FolderOpen,
            "files.viewer.notice.folder",
            Detail::Text(path.display().to_string()),
        ));
    }
    fits(meta.len(), preview::FILE, asked)?;
    text_of(std::fs::read(path).map_err(unreadable)?)
}

/// A file of `len` bytes loads within `limits` (past the soft one only
/// `asked`), or the notice that takes its place.
fn fits(len: u64, limits: Limits, asked: bool) -> Result<(), Notice> {
    match limits.fit(len, asked) {
        Fit::Load => Ok(()),
        fit => Err(Notice::too_large(
            "files.viewer.notice.too_large_preview",
            "files.viewer.notice.over_preview_before",
            "files.viewer.notice.over_preview_after",
            len,
            limits,
            fit,
        )),
    }
}

/// A file's bytes as text with their size, or the notice for a binary one.
fn text_of(bytes: Vec<u8>) -> Result<(String, u64), Notice> {
    let size = bytes.len() as u64;
    let binary = || Notice {
        size: Some(size),
        ..Notice::new(
            IconName::File,
            "files.viewer.notice.binary",
            Detail::Key("files.viewer.notice.binary_why"),
        )
    };
    if looks_binary(&bytes) {
        return Err(binary());
    }
    String::from_utf8(bytes)
        .map(|t| (t, size))
        .map_err(|_| binary())
}

/// `path` relative to `root`, with `/` (all of it outside `root`): on
/// another machine, as a path there reads, where a `\` is part of a name.
fn relative_text(root: &Folder, path: &Path) -> String {
    if root.is_remote() {
        let path = path.to_string_lossy();
        return gentle_core::remote_path::relative(&path, &root.to_string_lossy())
            .map_or_else(|| path.to_string(), str::to_string);
    }
    let rel = path.strip_prefix(root.path()).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

/// Another machine's file `path` as text with its size and stamp, read
/// there through `root`'s machine, or the reason it can't be shown, as
/// [`read_text`] gives it. It reads at most [`FS_READ_LIMIT`]: past that
/// nothing loads (no Load anyway). Nothing is read from this computer.
fn read_there(root: &Folder, path: &Path, asked: bool) -> Result<(String, u64, Stamp), Notice> {
    let unreadable = |why: String| {
        Notice::new(
            IconName::CircleAlert,
            "files.viewer.notice.unreadable",
            Detail::Text(why),
        )
    };
    let machine = root
        .machine()
        .ok_or_else(|| unreadable(path.display().to_string()))?;
    let limits = Limits {
        soft: preview::FILE.soft.min(FS_READ_LIMIT),
        hard: FS_READ_LIMIT,
    };
    let limit = if asked { limits.hard } else { limits.soft };
    let file = machine.read(path, limit).map_err(unreadable)?;
    fits(file.len, limits, asked)?;
    let stamp = stamp_of_there(&file);
    let (text, size) = text_of(file.data)?;
    Ok((text, size, stamp))
}

/// Another machine's file `path`'s stamp there; `None` when it can't be read.
fn stamp_there(root: &Folder, path: &Path) -> Option<Stamp> {
    root.machine()?
        .read(path, 0)
        .ok()
        .map(|file| stamp_of_there(&file))
}

/// What a read there says of the file's metadata.
fn stamp_of_there(file: &FsFile) -> Stamp {
    Stamp {
        modified: file
            .modified
            .map(|ms| UNIX_EPOCH + Duration::from_millis(ms)),
        len: file.len,
    }
}

/// Whether Markdown `text` shows images (`![…](…)` or `<img`).
fn has_images(text: &Rope) -> bool {
    let text = text.to_string();
    text.contains("![") || text.contains("<img")
}

/// The image a preview of another machine's file shows for `uri`: a
/// `data:` URL's and one on the web as here; a file's, whose path is that
/// machine's, never one of this computer's: an empty image, which draws
/// nothing (the preview says why).
fn image_there(embedded: &EmbeddedImages, uri: &SharedUri) -> ImageSource {
    if uri.starts_with("data:") {
        return embedded_image(embedded, uri).unwrap_or_else(|| uri.clone().into());
    }
    match local_target(Path::new(""), uri) {
        Some(_) => ImageSource::Image(Arc::new(Image::from_bytes(ImageFormat::Png, Vec::new()))),
        None => uri.clone().into(),
    }
}

/// A NUL byte in the first 8 KB, as git decides.
fn looks_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8192)].contains(&0)
}

/// Lines in a buffer, as the header counts them: a trailing newline doesn't
/// start another.
fn rope_lines(text: &Rope) -> usize {
    match text.len() {
        0 => 0,
        len => text.lines_len() - usize::from(text.byte(len - 1) == b'\n'),
    }
}

/// Files the pane can render: by extension, as editors and forges do.
fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["md", "markdown", "mdx", "mdown", "mkd"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// How far down the document an editor scrolled `top_row` rows is, from 0
/// at the top to 1 where its last row shows.
fn scroll_share(top_row: f32, total_rows: usize, visible_rows: usize) -> f32 {
    let range = total_rows.saturating_sub(visible_rows).max(1) as f32;
    (top_row / range).clamp(0., 1.)
}

/// Put the preview back where it was before a re-parse changed its block
/// count, which resets the list to the top.
fn restore_scroll(restore: &Cell<Option<(ListOffset, usize)>>, list: &ListState) {
    let Some((top, count)) = restore.get() else {
        return;
    };
    let now = list.item_count();
    if now == count {
        return;
    }
    restore.set(None);
    if now > 0 {
        list.scroll_to(ListOffset {
            item_ix: top.item_ix.min(now - 1),
            ..top
        });
    }
}

/// Decoded `data:` images by URL, so a frame doesn't decode them again.
pub type EmbeddedImages = Mutex<HashMap<SharedUri, Option<Arc<Image>>>>;

/// Where a preview image loads from: relative paths against the file's
/// directory, `data:` URLs decoded, anything else as the URL it is.
fn image_source(dir: &Path, embedded: &EmbeddedImages, uri: &SharedUri) -> ImageSource {
    let url: &str = uri;
    if url.starts_with("data:") {
        return embedded_image(embedded, uri).unwrap_or_else(|| uri.clone().into());
    }
    match local_target(dir, url) {
        Some(path) => path.into(),
        None => uri.clone().into(),
    }
}

/// The image a `data:` URL carries, decoded the first time it is asked for.
fn embedded_image(embedded: &EmbeddedImages, uri: &SharedUri) -> Option<ImageSource> {
    let mut cache = embedded.lock().unwrap_or_else(PoisonError::into_inner);
    // Typing inside a data URL makes a new one per keystroke.
    if cache.len() >= 32 && !cache.contains_key(uri) {
        cache.clear();
    }
    let image = cache.entry(uri.clone()).or_insert_with(|| data_image(uri));
    image.clone().map(ImageSource::Image)
}

/// An image that loads without the network: a `data:` URL's, or a local
/// file's (an absolute path or a `file:` URL). `None` for anything else,
/// network shares (`//host/share`, `\\host\share`) included.
pub fn offline_image(embedded: &EmbeddedImages, uri: &SharedUri) -> Option<ImageSource> {
    if uri.starts_with("data:") {
        return embedded_image(embedded, uri);
    }
    local_target(Path::new(""), uri)
        .filter(|path| {
            let bytes = path.as_os_str().as_encoded_bytes();
            let share = bytes.len() >= 2 && bytes[..2].iter().all(|b| matches!(b, b'/' | b'\\'));
            path.is_absolute() && !share
        })
        .map(Into::into)
}

/// Above a preview with Mermaid blocks and no renderer: what the blocks
/// are and a way to draw them (a one-time download, not part of the app).
fn diagram_banner(md: &Markdown, cx: &App) -> Option<Div> {
    mermaid::banner(md.diagram_blocks, "install-diagram-renderer", cx)
        .map(|banner| banner.mx_6().mt_3())
}

/// The image a base64 `data:` URL carries, if GPUI can decode its type.
fn data_image(url: &str) -> Option<Arc<Image>> {
    let (meta, data) = url.strip_prefix("data:")?.split_once(',')?;
    let format = ImageFormat::from_mime_type(meta.strip_suffix(";base64")?)?;
    let bytes = BASE64.decode(data.trim()).ok()?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// A clicked preview link: URLs in the browser, another Markdown file in
/// this pane (`pane`), other local files (relative to the Markdown file) in
/// their default app, in-page anchors nowhere.
fn open_link(
    dir: &Path,
    url: &str,
    focus: &FocusHandle,
    pane: EntityId,
    window: &mut Window,
    cx: &mut App,
) {
    let url = url.trim();
    if url.is_empty() || url.starts_with('#') {
        return;
    }
    match local_target(dir, url) {
        Some(path) if path.is_file() && is_markdown(&path) => {
            window.focus(focus, cx);
            window.dispatch_action(Box::new(ShowInPane { pane, path }), cx);
        }
        Some(path) if path.exists() => cx.open_with_system(&path),
        Some(_) => {}
        None => cx.open_url(url),
    }
}

/// A link or image target as a local path, relative ones against `dir`.
/// `None` for URLs with a scheme other than `file:`, and for bare anchors.
fn local_target(dir: &Path, url: &str) -> Option<PathBuf> {
    let url = url.trim();
    let rest = match url.strip_prefix("file://") {
        Some(rest) => rest,
        None if has_scheme(url) => return None,
        None => url,
    };
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let path = percent_decode(&rest[..end]);
    // An absolute path replaces `dir`.
    (!path.is_empty()).then(|| dir.join(path))
}

/// `url` starts with a URL scheme (`https:`, `mailto:`). A single letter is
/// a Windows drive, not a scheme.
fn has_scheme(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `%XX` escapes decoded; text that doesn't decode to UTF-8 stays as is.
fn percent_decode(text: &str) -> String {
    if !text.contains('%') {
        return text.to_string();
    }
    let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// What a file's metadata says about its content: a change in either means
/// someone wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

/// `path`'s stamp, `None` when it is gone or unreadable.
fn stamp_of(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    Some(Stamp {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

/// What an outside write to the file means for the buffer.
#[derive(Debug, PartialEq, Eq)]
enum Outside {
    /// The disk still holds the saved text (touched, or rewritten as is).
    Same,
    /// The disk now holds exactly the buffer: it becomes the saved text.
    Adopt,
    /// A clean buffer follows the disk.
    Reload,
    /// Unsaved edits and a different disk text: the user decides.
    Conflict,
}

fn outside_write(disk: &str, saved: &Rope, buffer: &Rope) -> Outside {
    if *buffer == disk {
        Outside::Adopt
    } else if *saved == disk {
        Outside::Same
    } else if buffer == saved {
        Outside::Reload
    } else {
        Outside::Conflict
    }
}

/// Replace the editor's text, keeping its selection and scroll where they
/// were so an outside write doesn't jump the view.
fn replace_buffer(editor: &Entity<EditorState>, text: String, window: &mut Window, cx: &mut App) {
    editor.update(cx, |state, cx| {
        let range = state.selected_range();
        let reversed = state.is_selection_reversed();
        let scroll = state.scroll_offset();
        state.set_value(text, window, cx);
        let len = state.text().len();
        state.set_selected_range_with_direction(
            range.start.min(len)..range.end.min(len),
            reversed,
            cx,
        );
        state.set_scroll_offset(scroll, cx);
    });
}

/// Save `text` to `path` and return the file's new stamp.
fn save_rope(path: &Path, text: &Rope) -> io::Result<Option<Stamp>> {
    atomic_write(path, |out| {
        text.chunks()
            .try_for_each(|chunk| out.write_all(chunk.as_bytes()))
    })?;
    Ok(stamp_of(path))
}

/// Replace the file at `path` with what `write` produces. The bytes go to a
/// sibling temp file that takes the file's permissions and is renamed over
/// it, so a failed write leaves the file as it was. A symlink is followed:
/// the link stays and its target is replaced.
fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let target = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let permissions = match fs::metadata(&target) {
        Ok(meta) if meta.permissions().readonly() => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the file is read-only",
            ));
        }
        Ok(meta) => Some(meta.permissions()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file path"))?;
    let temp = target.with_file_name(format!(
        ".{}.{}-{}.saving",
        name.to_string_lossy(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        let mut out = BufWriter::new(file);
        write(&mut out)?;
        let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// A diff of `size` bytes loads, or the notice that takes its place.
fn patch_fits(size: u64, asked: bool) -> Result<(), Notice> {
    match preview::PATCH.fit(size, asked) {
        Fit::Load => Ok(()),
        fit => Err(Notice::too_large(
            "files.viewer.notice.too_large_diff",
            "files.viewer.notice.over_diff_before",
            "files.viewer.notice.over_diff_after",
            size,
            preview::PATCH,
            fit,
        )),
    }
}

/// What `commit` changed in one file, against `parent` (the empty tree for a
/// root commit); `asked` loads it past the soft size limit.
fn load_commit_patch(
    root: &Folder,
    abs: &Path,
    rel: &str,
    commit: &str,
    parent: Option<&str>,
    asked: bool,
) -> Result<String, Notice> {
    let target = pathspec(root, abs, rel);
    let mut args = match parent {
        Some(parent) => vec!["diff", "--no-color", "--no-ext-diff", parent, commit],
        None => vec!["show", "--format=", "--no-color", "--no-ext-diff", commit],
    };
    args.extend(["--", target.as_ref()]);
    let Some(patch) = read(root, &args)? else {
        return Err(Notice::new(
            IconName::GitBranch,
            "files.viewer.notice.commit_missing",
            Detail::Text(commit.get(..7).unwrap_or(commit).to_string()),
        ));
    };
    patch_fits(patch.len() as u64, asked)?;
    Ok(patch)
}

/// The unified diff for one file: staged and unstaged changes against HEAD,
/// or the whole file as added when it is untracked; `asked` loads it past
/// the soft size limit.
fn load_patch(root: &Folder, abs: &Path, rel: &str, asked: bool) -> Result<String, Notice> {
    let target = pathspec(root, abs, rel);
    let diff = |extra: &[&str]| {
        let mut args = vec!["diff", "--no-color", "--no-ext-diff"];
        args.extend_from_slice(extra);
        args.extend(["--", target.as_ref()]);
        read(root, &args)
    };
    // A repository without commits has no HEAD: staged, else unstaged.
    let tracked = match diff(&["HEAD"])? {
        Some(patch) => Some(patch),
        None => match diff(&["--cached"])?.filter(|p| !p.trim().is_empty()) {
            Some(patch) => Some(patch),
            None => diff(&[])?,
        },
    };
    let Some(patch) = tracked else {
        return Err(Notice::new(
            IconName::GitBranch,
            "files.not_a_git_repo",
            Detail::Text(root.display().to_string()),
        ));
    };
    if !patch.trim().is_empty() {
        patch_fits(patch.len() as u64, asked)?;
        return Ok(patch);
    }
    let untracked = read(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            target.as_ref(),
        ],
    )?
    .is_some_and(|s| s.starts_with("??"));
    if !untracked {
        return Err(Notice::new(
            IconName::CircleCheck,
            "files.viewer.notice.no_changes",
            Detail::Key("files.viewer.notice.matches_head"),
        ));
    }
    if root.is_remote() {
        // Its content is that machine's: git there prints it as new.
        let Some(patch) = git::new_file_patch(root, rel).map_err(unread)? else {
            return Err(Notice::new(
                IconName::CircleAlert,
                "files.viewer.notice.unreadable",
                Detail::Text(rel.to_string()),
            ));
        };
        // An empty file prints nothing there: it reads as one here does.
        if patch.is_empty() {
            return Ok(untracked_patch(rel, ""));
        }
        patch_fits(patch.len() as u64, asked)?;
        return Ok(patch);
    }
    // Its patch is the file plus a byte a line: the file's size decides.
    patch_fits(fs::metadata(abs).map_or(0, |m| m.len()), asked)?;
    let (text, _) = read_text(abs, true)?;
    Ok(untracked_patch(rel, &text))
}

/// The file as git reads it for the repository at `root`: where the
/// repository's agents run (`backend::there`) on this computer; relative to
/// `root` on another machine, whose paths aren't this computer's.
fn pathspec(root: &Folder, abs: &Path, rel: &str) -> String {
    if root.is_remote() {
        rel.to_string()
    } else {
        crate::features::backend::there(root, abs)
    }
}

/// git's output for `args` in `root`, `None` when git failed; on another
/// machine, the notice for why it couldn't be read there.
fn read(root: &Folder, args: &[&str]) -> Result<Option<String>, Notice> {
    git::read(root, args).map_err(unread)
}

/// Why a read on another machine shows nothing, as the pane says it.
fn unread(why: git::Unread) -> Notice {
    match why {
        git::Unread::Cut => Notice::new(
            IconName::TriangleAlert,
            "files.viewer.notice.too_large_diff",
            Detail::Key("files.viewer.notice.cut_on_machine"),
        ),
        git::Unread::Machine(why) => Notice::new(
            IconName::CircleAlert,
            "files.viewer.notice.diff_unreadable",
            Detail::Text(why),
        ),
    }
}

/// A path's breadcrumb from its `/`-separated `rel` text: the folders
/// (muted) and the name (bold).
fn crumbs(rel: &str) -> (String, String) {
    match rel.rsplit_once('/') {
        Some((dir, leaf)) => (format!("{dir}/"), leaf.to_string()),
        None => (String::new(), rel.to_string()),
    }
}

/// A git-style patch adding `text` as the new file `path`.
fn untracked_patch(path: &str, text: &str) -> String {
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n"
    );
    if text.is_empty() {
        return patch;
    }
    let lines: Vec<&str> = text.lines().collect();
    patch.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
    for line in &lines {
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
    }
    if !text.ends_with('\n') {
        patch.push_str("\\ No newline at end of file\n");
    }
    patch
}

/// The single file of a one-path patch, or a notice for binary, empty or
/// malformed patches.
fn parse_patch(patch: &str) -> Result<DiffFile, Notice> {
    let files = DiffFile::parse(patch).map_err(|e| {
        Notice::new(
            IconName::CircleAlert,
            "files.viewer.notice.diff_unreadable",
            Detail::Text(e.to_string()),
        )
    })?;
    let Some(file) = files.into_iter().next() else {
        return Err(Notice::new(
            IconName::CircleCheck,
            "files.viewer.notice.no_changes",
            Detail::Key("files.viewer.notice.matches_head"),
        ));
    };
    if file.is_binary() {
        return Err(Notice::new(
            IconName::File,
            "files.viewer.notice.binary_changed",
            Detail::Key("files.viewer.notice.binary_changed_why"),
        ));
    }
    // `has_changes` also counts mode-only changes and empty added files.
    if file.additions() == 0 && file.deletions() == 0 {
        let detail = match file.status() {
            DiffFileStatus::Added => "files.viewer.notice.added_empty",
            DiffFileStatus::Deleted => "files.viewer.notice.deleted_empty",
            DiffFileStatus::Renamed => "files.viewer.notice.renamed_only",
            _ => "files.viewer.notice.mode_only",
        };
        return Err(Notice::new(
            IconName::CircleCheck,
            "files.viewer.notice.no_content",
            Detail::Key(detail),
        ));
    }
    Ok(file)
}

/// The status chip's text key, drawn in the interface language.
fn status_key(status: DiffFileStatus) -> &'static str {
    match status {
        DiffFileStatus::Added => "files.viewer.status_added",
        DiffFileStatus::Deleted => "files.viewer.status_deleted",
        DiffFileStatus::Renamed => "files.viewer.status_renamed",
        DiffFileStatus::Copied => "files.viewer.status_copied",
        DiffFileStatus::Conflicted => "files.viewer.status_conflict",
        _ => "files.viewer.status_modified",
    }
}

fn status_tint(status: DiffFileStatus) -> Hsla {
    match status {
        DiffFileStatus::Added => ui::success(),
        DiffFileStatus::Deleted | DiffFileStatus::Conflicted => ui::danger(),
        DiffFileStatus::Renamed | DiffFileStatus::Copied => ui::info(),
        _ => ui::warning(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::PathBuf;

    use gpui_kit::{ImageSource, Resource, SharedUri};

    use super::{
        EmbeddedImages, Outside, Rope, atomic_write, data_image, has_scheme, is_markdown,
        local_target, looks_binary, offline_image, outside_write, parse_patch, percent_decode,
        read_text, rope_lines, save_rope, scroll_share, status_key, untracked_patch,
    };

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gentle-viewer-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entries(dir: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    const MODIFIED: &str = "diff --git a/src/lib.rs b/src/lib.rs
index 3b18e51..a1c2d3e 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,4 +1,5 @@
 fn main() {
-    println!(\"hi\");
+    let name = \"gentle\";
+    println!(\"hi {name}\");
 }
 
";

    #[test]
    fn modified_patch_counts_changes() {
        let file = parse_patch(MODIFIED).expect("parses");
        assert_eq!(file.path().as_ref(), "src/lib.rs");
        assert_eq!((file.additions(), file.deletions()), (2, 1));
        assert_eq!(status_key(file.status()), "files.viewer.status_modified");
    }

    #[test]
    fn untracked_file_is_all_added() {
        let patch = untracked_patch("notes/todo.md", "# Todo\n- one\n- two");
        assert!(patch.contains("@@ -0,0 +1,3 @@\n+# Todo\n+- one\n+- two\n\\ No newline"));
        let file = parse_patch(&patch).expect("parses");
        assert_eq!(file.path().as_ref(), "notes/todo.md");
        assert_eq!((file.additions(), file.deletions()), (3, 0));
        assert_eq!(status_key(file.status()), "files.viewer.status_added");
    }

    #[test]
    fn empty_and_binary_patches_are_notices() {
        assert!(parse_patch("").is_err());
        assert!(parse_patch(&untracked_patch("empty.txt", "")).is_err());
        let binary = "diff --git a/logo.png b/logo.png
index 1111111..2222222 100644
Binary files a/logo.png and b/logo.png differ
";
        match parse_patch(binary) {
            Err(notice) => assert_eq!(notice.title, "files.viewer.notice.binary_changed"),
            Ok(_) => panic!("binary patches are notices"),
        }
    }

    #[test]
    fn text_detection() {
        assert!(looks_binary(b"PNG\0\x01"));
        assert!(!looks_binary("héllo".as_bytes()));
    }

    #[test]
    fn buffer_lines_ignore_a_trailing_newline() {
        for (text, lines) in [
            ("", 0),
            ("a", 1),
            ("a\n", 1),
            ("\n", 1),
            ("a\nb\n", 2),
            ("a\n\nb", 3),
            ("x\r\ny", 2),
        ] {
            assert_eq!(rope_lines(&Rope::from(text)), lines, "{text:?}");
        }
    }

    #[test]
    fn large_files_load_once_asked_up_to_the_hard_limit() {
        use gentle_core::preview::FILE;

        let dir = temp_dir("large");
        let big = dir.join("big.txt");
        fs::write(&big, "a\n".repeat(FILE.soft as usize / 2 + 1)).unwrap();
        let notice = read_text(&big, false).unwrap_err();
        assert!(notice.load_anyway, "{notice:?}");
        assert_eq!(notice.size, Some(FILE.soft + 2));
        let (text, size) = read_text(&big, true).unwrap();
        assert_eq!((text.len() as u64, size), (FILE.soft + 2, FILE.soft + 2));

        let huge = dir.join("huge.txt");
        fs::File::create(&huge)
            .unwrap()
            .set_len(FILE.hard + 1)
            .unwrap();
        let notice = read_text(&huge, true).unwrap_err();
        assert!(!notice.load_anyway, "{notice:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_round_trips_bytes() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("notes.md");
        fs::write(&path, "old").unwrap();
        // Large enough to span many rope chunks; CRLF, tabs, no final newline.
        let text = "línea\tuno ✓\r\n".repeat(20_000) + "end";
        save_rope(&path, &Rope::from(text.as_str())).unwrap();
        assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
        assert_eq!(entries(&dir), ["notes.md"]);
        // A file that is gone is written back.
        fs::remove_file(&path).unwrap();
        save_rope(&path, &Rope::from("back")).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "back");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_write_keeps_the_file() {
        let dir = temp_dir("failed");
        let path = dir.join("main.rs");
        fs::write(&path, "fn main() {}\n").unwrap();
        let result = atomic_write(&path, |out| {
            out.write_all(b"fn ma")?;
            Err(io::Error::other("disk full"))
        });
        assert_eq!(result.unwrap_err().to_string(), "disk full");
        assert_eq!(fs::read_to_string(&path).unwrap(), "fn main() {}\n");
        assert_eq!(entries(&dir), ["main.rs"], "the temp file is removed");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn save_keeps_permissions_and_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = temp_dir("perms");
        let script = dir.join("run.sh");
        fs::write(&script, "echo hi\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();
        let link = dir.join("link.sh");
        symlink(&script, &link).unwrap();
        save_rope(&link, &Rope::from("echo bye\n")).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&script).unwrap(), "echo bye\n");
        let mode = fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);

        // Read-only files are refused, not replaced.
        fs::set_permissions(&script, fs::Permissions::from_mode(0o444)).unwrap();
        let err = save_rope(&script, &Rope::from("nope")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&script).unwrap(), "echo bye\n");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn outside_writes_reload_clean_buffers_and_flag_dirty_ones() {
        let saved = Rope::from("v1");
        let clean = saved.clone();
        let edited = Rope::from("v1 + mine");
        assert_eq!(outside_write("v2", &saved, &clean), Outside::Reload);
        assert_eq!(outside_write("v2", &saved, &edited), Outside::Conflict);
        assert_eq!(outside_write("v1", &saved, &edited), Outside::Same);
        assert_eq!(outside_write("v1", &saved, &clean), Outside::Adopt);
        assert_eq!(outside_write("v1 + mine", &saved, &edited), Outside::Adopt);
    }

    #[test]
    fn markdown_files_by_extension() {
        for name in ["README.md", "notes.MARKDOWN", "page.mdx", "a.mdown"] {
            assert!(is_markdown(std::path::Path::new(name)), "{name}");
        }
        for name in ["README", "main.rs", "md"] {
            assert!(!is_markdown(std::path::Path::new(name)), "{name}");
        }
    }

    #[test]
    fn preview_links_resolve_against_the_file() {
        let dir = std::path::Path::new("/repo/docs");
        let local = |url| local_target(dir, url);
        assert_eq!(
            local("img/logo.png"),
            Some(PathBuf::from("/repo/docs/img/logo.png"))
        );
        assert_eq!(
            local("../README.md#install"),
            Some(PathBuf::from("/repo/docs/../README.md"))
        );
        assert_eq!(
            local("my%20notes.md?plain=1"),
            Some(PathBuf::from("/repo/docs/my notes.md"))
        );
        assert_eq!(local("/etc/hosts"), Some(PathBuf::from("/etc/hosts")));
        assert_eq!(
            local("file:///tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
        assert_eq!(
            local("docs/a:b.png"),
            Some(PathBuf::from("/repo/docs/docs/a:b.png"))
        );
        for url in [
            "https://example.com/a.png",
            "mailto:me@x.io",
            "data:image/png;base64,AA==",
            "#top",
            "",
        ] {
            assert_eq!(local(url), None, "{url}");
        }
        assert!(has_scheme("HTTPS://x") && has_scheme("git+ssh://x"));
        assert!(!has_scheme("C:/repo/a.md") && !has_scheme("a.md"));
        assert_eq!(percent_decode("%E2%9C%93 100%"), "✓ 100%");
        assert_eq!(percent_decode("%FF"), "%FF");
    }

    #[test]
    fn offline_images_never_reach_the_network() {
        let embedded = EmbeddedImages::default();
        let image = |url: &'static str| offline_image(&embedded, &SharedUri::from(url));
        assert!(matches!(
            image("data:image/png;base64,iVBORw0KGgo="),
            Some(ImageSource::Image(_))
        ));
        let file = if cfg!(windows) {
            "C:\\a.png"
        } else {
            "file:///tmp/a.png"
        };
        assert!(matches!(
            image(file),
            Some(ImageSource::Resource(Resource::Path(_)))
        ));
        for url in [
            "https://example.com/a.png",
            "//example.com/a.png",
            "file:////host/share/a.png",
            "\\\\host\\share\\a.png",
            "a.png",
            "data:text/plain,hi",
        ] {
            assert!(image(url).is_none(), "{url}");
        }
    }

    #[test]
    fn embedded_images_decode() {
        let png = data_image("data:image/png;base64,iVBORw0KGgo=").expect("decodes");
        assert_eq!(png.bytes(), b"\x89PNG\r\n\x1a\n");
        assert!(data_image("data:text/plain;base64,aGVsbG8=").is_none());
        assert!(data_image("data:image/png;base64,not*base64").is_none());
        assert!(data_image("https://example.com/logo.png").is_none());
    }

    #[test]
    fn split_scroll_share() {
        assert_eq!(scroll_share(0., 100, 40), 0.);
        assert_eq!(scroll_share(30., 100, 40), 0.5);
        assert_eq!(scroll_share(60., 100, 40), 1.);
        // Past the last line, and documents that fit.
        assert_eq!(scroll_share(90., 100, 40), 1.);
        assert_eq!(scroll_share(0., 10, 40), 0.);
    }

    /// What a diff pane shows once loaded: its status and line counts, or
    /// the notice's title in its place.
    fn shown(
        view: &gpui_kit::Entity<super::FileView>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> Result<(super::DiffFileStatus, usize, usize), String> {
        cx.run_until_parked();
        view.read_with(cx, |view, _| match &view.body {
            super::Body::Diff(_) => Ok(view.meta.change.unwrap()),
            super::Body::Notice { title, .. } => Err(title.to_string()),
            _ => Err("not loaded".into()),
        })
    }

    /// A remote tab's change, tracked or untracked, and a commit's file show
    /// the diff git prints on that machine, every read sent there as an
    /// exec in its folder (the untracked file's content too, through `git
    /// diff --no-index`): its folder isn't one on this computer, so nothing
    /// of it was read here. The pane names that repository, so it is never
    /// taken for a file here.
    #[gpui::test]
    fn another_machines_diffs_come_through_its_execs(cx: &mut gpui_kit::TestAppContext) {
        use super::DiffFileStatus::{Added, Modified};
        use crate::features::git::{self, Folder};

        let Some(dir) = git::tests::stat_dirty_repo("viewer-there") else {
            return;
        };
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let there = PathBuf::from(format!("/gs-viewer-nowhere-{}/app", std::process::id()));
        assert!(!there.exists());
        let first = git::run(&dir, &["rev-parse", "HEAD"]).unwrap();
        let first = first.trim().to_string();
        let (machine, heard) = git::tests::machine_at(&there, dir.path());
        let root = Folder::on(machine, &there);
        let open = |path: &str,
                    commit: Option<(String, Option<String>)>,
                    cx: &mut gpui_kit::TestAppContext| {
            let root = root.clone();
            let path = path.to_string();
            let (view, cx) = cx.add_window_view(move |window, cx| {
                super::FileView::machine_diff(root, path, commit, window, cx)
            });
            let shown = shown(&view, cx);
            let (title, folder) =
                view.read_with(cx, |view, _| (view.title(), view.machine_folder().cloned()));
            (shown, title.to_string(), folder)
        };

        let edited = open("edit.txt", None, cx);
        assert_eq!(
            edited,
            (
                Ok((Modified, 2, 1)),
                "edit.txt · diff".into(),
                Some(root.clone())
            )
        );
        heard.lock().unwrap().clear();
        assert_eq!(open("new.txt", None, cx).0, Ok((Added, 1, 0)));
        let untracked = heard.lock().unwrap().clone();
        assert!(
            untracked.iter().any(|exec| exec["argv"]
                == serde_json::json!([
                    "git",
                    "-c",
                    "core.fsmonitor=false",
                    "diff",
                    "--no-index",
                    "--no-color",
                    "--no-ext-diff",
                    "--",
                    "/dev/null",
                    "new.txt"
                ])),
            "{untracked:?}"
        );
        let committed = open("edit.txt", Some((first.clone(), None)), cx);
        assert_eq!(committed.0, Ok((Added, 2, 0)));
        assert_eq!(committed.1, format!("edit.txt · {}", &first[..7]));

        let heard = heard.lock().unwrap();
        assert!(!heard.is_empty());
        for exec in heard.iter() {
            assert_eq!(exec["argv"][0], "git", "{exec}");
            assert_eq!(exec["cwd"], there.to_string_lossy().as_ref(), "{exec}");
        }
        let _ = fs::remove_dir_all(dir.path());
    }

    /// A diff of a repository here reads it as before, with git on this
    /// computer and the untracked file from its disk: no machine is behind
    /// it, so nothing goes through a runner.
    #[gpui::test]
    fn a_diff_here_never_goes_through_a_machine(cx: &mut gpui_kit::TestAppContext) {
        use super::DiffFileStatus::{Added, Modified};
        use crate::features::git;

        let Some(dir) = git::tests::stat_dirty_repo("viewer-here") else {
            return;
        };
        cx.update(gpui_kit::init);
        for (path, change) in [("edit.txt", (Modified, 2, 1)), ("new.txt", (Added, 1, 0))] {
            let root = dir.to_path_buf();
            let (view, cx) = cx.add_window_view(move |window, cx| {
                super::FileView::diff(root.clone(), root.join(path), window, cx)
            });
            assert_eq!(shown(&view, cx), Ok(change), "{path}");
            view.read_with(cx, |view, _| {
                assert_eq!(view.machine_folder(), None);
                assert!(!view.patch.as_ref().unwrap().root.is_remote());
            });
        }
        let _ = fs::remove_dir_all(dir.path());
    }

    /// A pane's notice once loaded: its title and detail.
    fn notice(
        view: &gpui_kit::Entity<super::FileView>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> Option<(String, String)> {
        cx.run_until_parked();
        view.read_with(cx, |view, _| match &view.body {
            super::Body::Notice { title, detail, .. } => {
                Some((title.to_string(), detail.to_string()))
            }
            _ => None,
        })
    }

    /// The text a file pane shows, once loaded.
    fn text(
        view: &gpui_kit::Entity<super::FileView>,
        cx: &mut gpui_kit::VisualTestContext,
    ) -> Option<String> {
        cx.run_until_parked();
        view.read_with(cx, |view, cx| match &view.body {
            super::Body::Code(editor) => Some(editor.read(cx).text().to_string()),
            _ => None,
        })
    }

    /// Another machine's file (a remote tab's Files) shows its text read on
    /// that machine, read-only: there are no edits to keep and saving
    /// writes nothing, and a write there is followed. A binary one says so,
    /// and a Markdown one renders, saying its images there don't show
    /// here. Nothing of it is read from this computer: its folder there
    /// isn't one here.
    #[gpui::test]
    fn another_machines_file_shows_read_only_from_there(cx: &mut gpui_kit::TestAppContext) {
        use crate::features::git::{self, Folder};
        use pi_rpc::remote::relay::FS_READ_LIMIT;

        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let here = temp_dir("machine-file");
        fs::create_dir_all(here.join("src")).unwrap();
        fs::write(here.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(here.join("blob.bin"), [0u8, 1, 2]).unwrap();
        fs::write(here.join("notes.md"), "# Notes\n\n![logo](logo.png)\n").unwrap();
        let there = PathBuf::from(format!(
            "/gs-viewer-file-nowhere-{}/app",
            std::process::id()
        ));
        assert!(!there.exists());
        let (machine, heard) = git::tests::machine_at(&there, &here);
        let root = Folder::on(machine, &there);
        fn open<'a>(
            root: &Folder,
            path: PathBuf,
            cx: &'a mut gpui_kit::TestAppContext,
        ) -> (
            gpui_kit::Entity<super::FileView>,
            &'a mut gpui_kit::VisualTestContext,
        ) {
            let root = root.clone();
            cx.add_window_view(move |window, cx| {
                super::FileView::machine_file(root, path, window, cx)
            })
        }

        let (view, cx_main) = open(&root, root.join("src/main.rs"), cx);
        assert_eq!(text(&view, cx_main).as_deref(), Some("fn main() {}\n"));
        view.read_with(cx_main, |view, _| {
            assert!(view.edit.is_none(), "no edits to keep");
            assert!(!view.has_unsaved());
            assert_eq!(view.machine_folder(), Some(&root));
            assert_eq!(view.title(), "main.rs");
            assert_eq!(view.crumbs, ("src/".to_string(), "main.rs".to_string()));
        });
        let read = heard.lock().unwrap()[0].clone();
        assert_eq!(
            (&read["type"], &read["path"], &read["limit"]),
            (
                &serde_json::json!("fs_read"),
                &serde_json::json!(root.join("src/main.rs").to_string_lossy()),
                &serde_json::json!(FS_READ_LIMIT)
            )
        );
        cx_main
            .update(|window, cx| view.update(cx, |view, cx| view.save(&super::Save, window, cx)));
        cx_main.run_until_parked();
        assert_eq!(
            fs::read_to_string(here.join("src/main.rs")).unwrap(),
            "fn main() {}\n"
        );
        // Written there: shown as it is now.
        fs::write(here.join("src/main.rs"), "fn main() { two() }\n").unwrap();
        let (main, root_there) = (root.join("src/main.rs"), root.clone());
        let reread = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                let stamp = super::stamp_there(&root_there, &main).expect("its stamp there");
                let read = super::read_there(&root_there, &main, false);
                let failed = read.is_err();
                view.update(cx, |view, cx| {
                    assert!(view.stale_there(Some(stamp)), "written there");
                    view.changed_there(stamp, read, window, cx);
                    assert!(
                        !view.stale_there(Some(stamp)),
                        "not read again until it is written again"
                    );
                });
                failed
            })
        };
        assert!(!reread(cx_main));
        assert_eq!(
            text(&view, cx_main).as_deref(),
            Some("fn main() { two() }\n")
        );
        // Written there as something it can't show: what it showed stays,
        // and the next check doesn't read it whole again, nor any after
        // it, until it is written again.
        fs::write(here.join("src/main.rs"), [0u8, 1, 2, 3, 4, 5, 6, 7]).unwrap();
        assert!(reread(cx_main), "a binary file isn't shown as text");
        assert_eq!(
            text(&view, cx_main).as_deref(),
            Some("fn main() { two() }\n")
        );

        let (blob, cx_blob) = open(&root, root.join("blob.bin"), cx);
        assert_eq!(
            notice(&blob, cx_blob).map(|n| n.0),
            Some("Binary file".to_string())
        );

        let (notes, cx_notes) = open(&root, root.join("notes.md"), cx);
        assert!(text(&notes, cx_notes).is_some());
        notes.read_with(cx_notes, |view, _| {
            let md = view.markdown.as_ref().expect("rendered");
            assert_eq!(md.there.as_deref(), Some("studio"));
            assert!(md.has_images);
        });
        assert!(!there.exists());
        let _ = fs::remove_dir_all(&here);
    }

    /// A file of this computer's at the same path as another machine's
    /// (a decoy) is never read or written by that machine's file pane or
    /// its diffs: the pane shows what the machine sent, Save writes neither
    /// copy, and the diffs are what git prints there.
    #[gpui::test]
    fn a_decoy_here_at_the_machines_path_is_never_touched(cx: &mut gpui_kit::TestAppContext) {
        use super::DiffFileStatus::{Added, Modified};
        use crate::features::git::{self, Folder};

        let Some(repo) = git::tests::stat_dirty_repo("viewer-decoy") else {
            return;
        };
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        // This computer's copy, at the very path the machine's files have.
        let there = temp_dir("decoy");
        let decoys = [("edit.txt", "decoy\n"), ("new.txt", "d1\nd2\nd3\n")];
        for (name, text) in decoys {
            fs::write(there.join(name), text).unwrap();
        }
        let stamps = |dir: &std::path::Path| -> Vec<(String, std::time::SystemTime)> {
            ["edit.txt", "new.txt"]
                .iter()
                .map(|name| {
                    let path = dir.join(name);
                    (
                        fs::read_to_string(&path).unwrap(),
                        fs::metadata(&path).unwrap().modified().unwrap(),
                    )
                })
                .collect()
        };
        let (decoy_before, repo_before) = (stamps(&there), stamps(repo.path()));
        let (machine, _) = git::tests::machine_at(&there, repo.path());
        let root = Folder::on(machine, &there);

        let file_root = root.clone();
        let path = there.join("edit.txt");
        let (view, cx_file) = cx.add_window_view(move |window, cx| {
            super::FileView::machine_file(file_root, path, window, cx)
        });
        assert_eq!(
            text(&view, cx_file).as_deref(),
            Some("a\nc\nd\n"),
            "the machine's"
        );
        cx_file.update(|window, cx| {
            view.update(cx, |view, cx| {
                if let super::Body::Code(editor) = &view.body {
                    let editor = editor.clone();
                    super::replace_buffer(&editor, "edited here\n".into(), window, cx);
                }
                view.save(&super::Save, window, cx)
            })
        });
        cx_file.run_until_parked();

        for (path, change) in [("edit.txt", (Modified, 2, 1)), ("new.txt", (Added, 1, 0))] {
            let root = root.clone();
            let (view, cx_diff) = cx.add_window_view(move |window, cx| {
                super::FileView::machine_diff(root, path.to_string(), None, window, cx)
            });
            assert_eq!(shown(&view, cx_diff), Ok(change), "{path}: git's there");
        }
        assert_eq!(stamps(&there), decoy_before, "the decoy, untouched");
        assert_eq!(stamps(repo.path()), repo_before, "the machine's, unsaved");
        let _ = fs::remove_dir_all(&there);
        let _ = fs::remove_dir_all(repo.path());
    }

    /// A file here opens as before: read from this computer's disk,
    /// editable, with no machine behind it.
    #[gpui::test]
    fn a_file_here_never_goes_through_a_machine(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = temp_dir("file-here");
        let path = dir.join("main.rs");
        fs::write(&path, "fn main() {}\n").unwrap();
        let (view, cx) =
            cx.add_window_view(move |window, cx| super::FileView::open(path, window, cx));
        assert_eq!(text(&view, cx).as_deref(), Some("fn main() {}\n"));
        view.read_with(cx, |view, _| {
            assert!(view.edit.is_some(), "editable");
            assert!(view.remote.is_none());
            assert_eq!(view.machine_folder(), None);
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// An empty new file on another machine reads as one here does ("A
    /// new, empty file."), not as no change; a diff whose output came cut
    /// says it is too large, and a machine that can't be reached says the
    /// diff couldn't be read, naming why.
    #[gpui::test]
    fn another_machines_diff_says_what_this_computers_would(cx: &mut gpui_kit::TestAppContext) {
        use crate::features::git::{self, Folder};
        use pi_rpc::remote::relay::ExecOutput;

        let Some(dir) = git::tests::stat_dirty_repo("viewer-empty") else {
            return;
        };
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        fs::write(dir.join("empty.txt"), "").unwrap();
        let there = PathBuf::from(format!(
            "/gs-viewer-empty-nowhere-{}/app",
            std::process::id()
        ));
        let (machine, _) = git::tests::machine_at(&there, dir.path());
        let diff = |root: Folder, cx: &mut gpui_kit::TestAppContext| {
            let (view, cx) = cx.add_window_view(move |window, cx| {
                super::FileView::machine_diff(root, "empty.txt".into(), None, window, cx)
            });
            notice(&view, cx)
        };
        let root = dir.to_path_buf();
        let (view, cx_here) = cx.add_window_view(move |window, cx| {
            super::FileView::diff(root.clone(), root.join("empty.txt"), window, cx)
        });
        let here = notice(&view, cx_here);
        assert_eq!(
            here,
            Some((
                "No content changes".to_string(),
                "A new, empty file.".to_string()
            ))
        );
        assert_eq!(diff(Folder::on(machine, &there), cx), here);

        let cut = git::tests::answering(ExecOutput {
            code: Some(0),
            stdout: "diff --git a/empty.txt b/empty.txt\n".into(),
            stderr: String::new(),
            truncated: true,
        });
        assert_eq!(
            diff(Folder::on(cut, &there), cx),
            Some((
                "Diff too large".to_string(),
                "The machine sent only part of it, so it isn't shown.".to_string()
            ))
        );
        let (gone, _) = git::tests::played_machine(false);
        let (title, why) = diff(Folder::on(gone, &there), cx).unwrap();
        assert_eq!(title, "Couldn't read the diff");
        assert!(why.starts_with("studio: "), "{why}");
        let _ = fs::remove_dir_all(dir.path());
    }
}
