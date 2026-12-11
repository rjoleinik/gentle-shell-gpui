//! Folder explorer in the style of oil.nvim: one directory at a time, driven
//! from the keyboard, to pick where Gentle Shell opens. ↵ enters a folder,
//! `-` (or ←, or ⌫ with nothing typed) goes to the parent, `~` goes home and
//! typing filters; an absolute path typed or pasted instead goes there on ↵.
//! With agents running in a WSL distro it browses the distro's tree, read as
//! Linux paths (`/home/me`), the way an editor attached to WSL does; a header
//! button crosses to Windows folders and back.
//! ⌘↵ / Ctrl+↵ opens an agent tab in the selected folder (or the one shown),
//! ⌥↵ / Alt+↵ a terminal; both show the workspace rooted there, creating it,
//! like `gsd <folder>`. The folders last opened or closed as workspaces top
//! the folder it opens on while nothing is typed.
//! On a machine running `gentle-shell-server` ([`ExplorerView::remote`]) it
//! browses that machine's folders through its connection instead, and
//! opening a folder starts a session there. Opened for a tab working on
//! that machine, it starts in the tab's folder there and also offers to
//! show another folder in the tab's Files and Git
//! ([`ExplorerEvent::ShowInTab`]).
//! Opened to pick a folder ([`ExplorerView::picking`]), on this computer or
//! another machine, its main action chooses the folder instead
//! ([`ExplorerEvent::Pick`]) and nothing opens.

use crate::shared::button::ActionButton;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gentle_core::backend::Backend;
use gentle_core::explorer::{
    Entry, distro_crumbs, local_crumbs, typed_parent, typed_path, typed_remote_path, visible,
};

use crate::shared::ui;

#[cfg(test)]
mod tests;

/// Directories with more entries than this list only the first ones.
const MAX_ENTRIES: usize = 5_000;

pub enum ExplorerEvent {
    /// Open an agent tab in this folder's workspace.
    OpenAgent(PathBuf),
    /// Open a terminal tab in this folder's workspace.
    OpenTerminal(PathBuf),
    OpenFile(PathBuf),
    /// Show this folder of the remote machine in the tab's Files and Git.
    ShowInTab(PathBuf),
    /// The folder chosen, when it was opened to pick one.
    Pick(PathBuf),
    Close,
}

impl EventEmitter<ExplorerEvent> for ExplorerView {}

/// The machine a remote explorer browses.
struct RemoteMachine {
    fingerprint: String,
    name: String,
    /// Opened for a tab working there: it offers to show a folder in it.
    for_tab: bool,
}

pub struct ExplorerView {
    /// The folder it opened on: the recent folders show there.
    start: PathBuf,
    /// Folders last opened or closed as workspaces, most recent first.
    recent: Vec<PathBuf>,
    /// How many of `recent` show now, before the entries: all of them on
    /// `start` with nothing typed, else none. Selection indices count them
    /// first.
    recent_shown: usize,
    /// Where agents run: in a WSL distro the explorer starts in its tree,
    /// and a Linux path typed on Windows is in it.
    backend: Backend,
    /// Set when it browses another machine's folders.
    remote: Option<RemoteMachine>,
    /// Opened to pick a folder: its main action chooses one.
    pick: bool,
    /// The folder the filter names as an absolute path, which ↵ goes to.
    typed: Option<PathBuf>,
    /// The folder last asked for, as asked (`~` stays `~`): a typed path
    /// completes from it while it is the typed path's folder.
    asked: Option<PathBuf>,
    /// The listing on its way completes a typed path: it keeps the filter.
    keep_filter: bool,
    dir: PathBuf,
    entries: Vec<Entry>,
    /// Folders holding a `.git`, marked as repositories.
    repos: HashSet<String>,
    /// `entries` matching the filter, as shown.
    shown: Vec<Entry>,
    selected: usize,
    filter: Entity<InputState>,
    /// Why `dir` couldn't be listed.
    error: Option<String>,
    scroll: UniformListScrollHandle,
    /// The folder being read off the UI thread; a newer navigation replaces
    /// it, which drops the older read.
    listing: Task<()>,
    _subscription: Subscription,
}

impl ExplorerView {
    /// Opens on `dir`, with `recent` folders (most recent first) on top of
    /// it; `dir` itself is left out of them, as Open here opens it. `backend`
    /// is where agents run.
    pub fn new(
        dir: PathBuf,
        mut recent: Vec<PathBuf>,
        backend: Backend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = crate::features::workspaces::root_key(dir.clone());
        recent.retain(|folder| *folder != shown);
        // Agents in a WSL distro: browse its tree, unless the folder it opens
        // on is already there. The distro's home is found off the UI thread,
        // and the folder first shown becomes the start.
        let to_distro = cfg!(windows)
            && matches!(backend, Backend::Wsl { .. })
            && backend.distro_path(&dir.to_string_lossy()).is_none();
        let start = if to_distro {
            PathBuf::new()
        } else {
            dir.clone()
        };
        let mut this = Self::empty(start, recent, backend, None, window, cx);
        if to_distro {
            this.go_distro(window, cx);
        } else {
            this.load(dir, None, window, cx);
        }
        this
    }

    /// Browses the folders of the machine whose key is `fingerprint`, called
    /// `name`, from its home; opening one starts a session there. With
    /// `tab`, the folder there a tab shows, from that folder instead, also
    /// offering to show the folder shown in that tab.
    pub fn remote(
        fingerprint: String,
        name: String,
        tab: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let remote = RemoteMachine {
            fingerprint,
            name,
            for_tab: tab.is_some(),
        };
        let mut this = Self::empty(
            PathBuf::new(),
            Vec::new(),
            Backend::default(),
            Some(remote),
            window,
            cx,
        );
        this.list_remote(tab.unwrap_or_else(|| "~".into()), None, window, cx);
        this
    }

    /// Its main action (and ⌘↵) chooses the folder instead of opening
    /// anything there.
    pub fn picking(mut self) -> Self {
        self.pick = true;
        self
    }

    /// Nothing read yet, the filter focused.
    fn empty(
        start: PathBuf,
        recent: Vec<PathBuf>,
        backend: Backend,
        remote: Option<RemoteMachine>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::shared::language::text(
                cx,
                "explorer.filter_placeholder",
            ))
        });
        filter.update(cx, |state, cx| state.focus(window, cx));
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.refilter(None, window, cx);
                }
            },
        );
        Self {
            start,
            recent,
            recent_shown: 0,
            backend,
            remote,
            pick: false,
            typed: None,
            asked: None,
            keep_filter: false,
            dir: PathBuf::new(),
            entries: Vec::new(),
            repos: HashSet::new(),
            shown: Vec::new(),
            selected: 0,
            filter,
            error: None,
            scroll: UniformListScrollHandle::new(),
            listing: Task::ready(()),
            _subscription: subscription,
        }
    }

    /// Show `dir` once it is read, selecting the entry named `select` when it
    /// is there. The folder shown stays until then.
    fn load(
        &mut self,
        dir: PathBuf,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.asked = Some(dir.clone());
        if self.remote.is_some() {
            self.list_remote(remote_path(&dir), select, window, cx);
        } else {
            self.list(move || (dir, select), window, cx);
        }
    }

    /// Show the folder `find` names, off the UI thread (it may ask the
    /// backend or touch a slow share), with the entry it names selected.
    fn list(
        &mut self,
        find: impl FnOnce() -> (PathBuf, Option<String>) + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.listing = cx.spawn_in(window, async move |this, cx| {
            let (dir, select, read) = cx
                .background_executor()
                .spawn(async move {
                    let (dir, select) = find();
                    let read = read_dir(&dir);
                    (dir, select, read)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.show(dir, read, select, window, cx)
            });
        });
    }

    /// Show the remote machine's folder `path` once it answers, with the
    /// entry named `select` selected.
    fn list_remote(
        &mut self,
        path: String,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.asked = Some(PathBuf::from(&path));
        let Some(machine) = &self.remote else {
            return;
        };
        let asked = crate::features::remote::browse(&machine.fingerprint, &path, cx);
        self.listing = cx.spawn_in(window, async move |this, cx| {
            let browsed = match asked {
                Ok(answer) => answer
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("The connection to that machine closed.".into())),
                Err(why) => Err(why),
            };
            let _ = this.update_in(cx, |this, window, cx| match browsed {
                Ok((dir, found)) => {
                    let repos = found
                        .iter()
                        .filter(|e| e.repo)
                        .map(|e| e.name.clone())
                        .collect();
                    let entries = found
                        .into_iter()
                        .map(|e| Entry {
                            name: e.name,
                            is_dir: e.dir,
                        })
                        .collect();
                    this.show(PathBuf::from(dir), Ok((entries, repos)), select, window, cx)
                }
                Err(why) => this.show(
                    PathBuf::from(path),
                    Err(std::io::Error::other(why)),
                    select,
                    window,
                    cx,
                ),
            });
        });
    }

    /// Go to `path`, a typed one: a file shows in its folder, selected.
    fn go_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // The machine says whether it is a folder.
        if self.remote.is_some() {
            self.list_remote(remote_path(&path), None, window, cx);
            return;
        }
        self.list(
            move || match (path.is_file(), path.parent(), path.file_name()) {
                (true, Some(parent), Some(name)) => (
                    parent.to_path_buf(),
                    Some(name.to_string_lossy().into_owned()),
                ),
                _ => (path, None),
            },
            window,
            cx,
        );
    }

    /// Browse the WSL distro agents run in: its user's home, else its root.
    fn go_distro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.list(
            move || {
                let home = crate::features::backend::remote_home(&backend);
                let dir = backend.host_path(home.as_deref().unwrap_or("/"));
                (PathBuf::from(dir), None)
            },
            window,
            cx,
        );
    }

    fn show(
        &mut self,
        dir: PathBuf,
        read: std::io::Result<(Vec<Entry>, HashSet<String>)>,
        select: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (entries, repos, error) = match read {
            Ok((entries, repos)) => (entries, repos, None),
            Err(error) => (Vec::new(), HashSet::new(), Some(error.to_string())),
        };
        if self.start.as_os_str().is_empty() {
            self.start = dir.clone();
        }
        self.dir = dir;
        self.entries = entries;
        self.repos = repos;
        self.error = error;
        if !std::mem::take(&mut self.keep_filter) {
            self.filter
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.refilter(select, window, cx);
    }

    fn refilter(&mut self, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        self.typed = match &self.remote {
            Some(_) => typed_remote_path(&filter),
            None => typed_path(&filter, &self.backend, cfg!(windows)),
        }
        .map(PathBuf::from);
        // A typed path completes: its folder's entries that match its last
        // part, once that folder is listed (asked for here otherwise).
        let completing = self.typed.as_ref().and_then(|typed| {
            let typed = typed.to_string_lossy();
            typed_parent(&typed).map(|(parent, prefix)| (PathBuf::from(parent), prefix.to_string()))
        });
        self.shown = match (self.typed.is_some(), completing) {
            (false, _) => visible(&self.entries, &filter),
            (true, Some((parent, prefix))) if self.asked.as_ref() == Some(&parent) => {
                if self.error.is_some() {
                    Vec::new()
                } else {
                    visible(&self.entries, &prefix)
                }
            }
            (true, Some((parent, _))) => {
                self.keep_filter = true;
                self.load(parent, None, window, cx);
                Vec::new()
            }
            (true, None) => Vec::new(),
        };
        self.recent_shown = if filter.is_empty() && self.dir == self.start {
            self.recent.len()
        } else {
            0
        };
        self.selected = select
            .and_then(|name| self.shown.iter().position(|e| e.name == name))
            .map_or(0, |i| i + self.recent_shown);
        self.scroll
            .scroll_to_item(self.list_index(self.selected), ScrollStrategy::Nearest);
        cx.notify();
    }

    /// ⇥ on a typed path: its last part becomes the folder selected, and
    /// the path goes on into it.
    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry().filter(|e| e.is_dir).cloned() else {
            return;
        };
        let Some(typed) = self
            .typed
            .as_ref()
            .map(|t| t.to_string_lossy().into_owned())
        else {
            return;
        };
        let Some((parent, _)) = typed_parent(&typed) else {
            return;
        };
        let separator = if parent.ends_with('\\') { '\\' } else { '/' };
        let path = format!("{parent}{}{separator}", entry.name);
        self.filter
            .update(cx, |state, cx| state.set_value(path, window, cx));
        self.refilter(None, window, cx);
    }

    /// Selectable rows: the recent folders shown, then the entries.
    fn rows(&self) -> usize {
        self.recent_shown + self.shown.len()
    }

    /// Where selectable row `row` draws in the list: the recent folders sit
    /// under a Recent header, the entries under one of their own.
    fn list_index(&self, row: usize) -> usize {
        match self.recent_shown {
            0 => row,
            recent if row < recent => row + 1,
            _ => row + 2,
        }
    }

    fn selected_recent(&self) -> Option<&PathBuf> {
        self.recent[..self.recent_shown].get(self.selected)
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.shown
            .get(self.selected.checked_sub(self.recent_shown)?)
    }

    /// The folder an "open here" acts on: the selected recent folder or
    /// folder, else the one shown; none until the first folder is read, nor
    /// while a path is typed and no folder of it is selected (↵ goes there
    /// first).
    fn target(&self) -> Option<PathBuf> {
        if self.dir.as_os_str().is_empty() {
            return None;
        }
        if self.typed.is_some() {
            return self
                .selected_entry()
                .filter(|entry| entry.is_dir)
                .map(|entry| self.dir.join(&entry.name));
        }
        if let Some(folder) = self.selected_recent() {
            return Some(folder.clone());
        }
        Some(match self.selected_entry() {
            Some(entry) if entry.is_dir => self.dir.join(&entry.name),
            _ => self.dir.clone(),
        })
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows() == 0 {
            return;
        }
        let len = self.rows() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.scroll
            .scroll_to_item(self.list_index(self.selected), ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Enter selectable row `index`: browse into a recent folder or a
    /// folder, open a file.
    fn enter(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(folder) = self.recent[..self.recent_shown].get(index).cloned() {
            self.load(folder, None, window, cx);
            return;
        }
        let Some(entry) = index
            .checked_sub(self.recent_shown)
            .and_then(|i| self.shown.get(i))
            .cloned()
        else {
            return;
        };
        let path = self.dir.join(&entry.name);
        if entry.is_dir {
            self.load(path, None, window, cx);
        } else if self.remote.is_none() && !self.pick {
            cx.emit(ExplorerEvent::OpenFile(path));
        }
    }

    fn go_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else {
            return;
        };
        let from = self
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        self.load(parent, from, window, cx);
    }

    /// `~`: the home of the tree shown, the distro's, the remote machine's
    /// or this computer's.
    fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() {
            self.list_remote("~".into(), None, window, cx);
        } else if self.in_distro() {
            self.go_distro(window, cx);
        } else {
            self.go_local_home(window, cx);
        }
    }

    fn go_local_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(home) = dirs::home_dir() {
            self.load(home, None, window, cx);
        }
    }

    /// Whether the folder shown is in the WSL distro agents run in.
    fn in_distro(&self) -> bool {
        self.remote.is_none()
            && self
                .backend
                .distro_path(&self.dir.to_string_lossy())
                .is_some()
    }

    /// How `path` reads: its Linux path when it is in the WSL distro agents
    /// run in, else as it is.
    fn display_path(&self, path: &Path) -> PathBuf {
        if self.remote.is_some() {
            return path.to_path_buf();
        }
        self.backend
            .distro_path(&path.to_string_lossy())
            .map_or_else(|| path.to_path_buf(), PathBuf::from)
    }

    fn open_agent(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.target() {
            cx.emit(if self.pick {
                ExplorerEvent::Pick(target)
            } else {
                ExplorerEvent::OpenAgent(target)
            });
        }
    }

    /// A terminal opens on this computer only: none for a remote machine,
    /// nor while picking a folder.
    fn open_terminal(&mut self, cx: &mut Context<Self>) {
        if self.remote.is_none()
            && !self.pick
            && let Some(target) = self.target()
        {
            cx.emit(ExplorerEvent::OpenTerminal(target));
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let secondary = if cfg!(target_os = "macos") {
            m.platform
        } else {
            m.control
        };
        let typed = !self.filter.read(cx).value().is_empty();
        match keystroke.key.as_str() {
            "escape" if typed => {
                self.filter
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.refilter(None, window, cx);
            }
            "escape" => cx.emit(ExplorerEvent::Close),
            "enter" if secondary => self.open_agent(cx),
            "enter" if m.alt => self.open_terminal(cx),
            // A typed path: into the folder it completes to, else there.
            "enter" => match self.typed.clone() {
                Some(_) if self.selected_entry().is_some_and(|e| e.is_dir) => {
                    self.enter(self.selected, window, cx)
                }
                Some(path) => self.go_to(path, window, cx),
                None => self.enter(self.selected, window, cx),
            },
            // ⇥ completes a typed path to the folder selected.
            "tab" if self.typed.is_some() => self.complete(window, cx),
            "up" => self.move_selection(-1, cx),
            "down" => self.move_selection(1, cx),
            "p" if m.control => self.move_selection(-1, cx),
            "n" if m.control => self.move_selection(1, cx),
            "right"
                if !typed
                    && (self.selected_recent().is_some()
                        || self.selected_entry().is_some_and(|e| e.is_dir)) =>
            {
                self.enter(self.selected, window, cx)
            }
            "left" | "backspace" if !typed && !m.modified() => self.go_up(window, cx),
            // oil's keys, while nothing is typed (then they filter as usual).
            "-" if !typed && !m.modified() => self.go_up(window, cx),
            _ if !typed && keystroke.key_char.as_deref() == Some("~") => self.go_home(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The path shown as clickable segments: click one to go there. The
    /// current folder always shows whole (truncated only when it alone is
    /// wider than the row); the earlier segments give way from the first.
    fn render_crumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // In the distro: its name, then the Linux path's folders.
        let mut crumbs: Vec<(String, PathBuf)> =
            match distro_crumbs(&self.dir.to_string_lossy(), &self.backend)
                .filter(|_| self.remote.is_none())
            {
                Some(crumbs) => crumbs
                    .into_iter()
                    .map(|crumb| (crumb.label, PathBuf::from(crumb.path)))
                    .collect(),
                None => local_crumbs(&self.dir)
                    .into_iter()
                    .map(|crumb| (crumb.label, PathBuf::from(crumb.path)))
                    .collect(),
            };
        let full = SharedString::from(self.display_path(&self.dir).display().to_string());
        let current = crumbs.pop().map(|(label, path)| {
            self.render_crumb(crumbs.len(), label, path, Some(full), cx)
                // Never yields to the earlier segments, only to the row.
                .flex_shrink_0()
                .max_w_full()
        });
        let height = rems(24. / 16.);
        h_flex()
            .debug_selector(|| "explorer-crumbs".into())
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_0p5()
            .text_size(rems(13. / 16.))
            .child(
                // One row pinned to its end: when the path is longer than
                // the room, the first segments run off the left edge and
                // are clipped, the later ones stay next to the current
                // folder with no gap before them.
                h_flex()
                    .min_w_0()
                    .h(height)
                    .justify_end()
                    .gap_0p5()
                    .overflow_hidden()
                    .children(crumbs.into_iter().enumerate().map(|(i, (label, path))| {
                        self.render_crumb(i, label, path, None, cx)
                            .flex_none()
                            .h(height)
                    })),
            )
            .children(current.map(|crumb| crumb.h(height)))
    }

    /// Segment `i` of the path: a chevron after the first, then its label,
    /// with the full path in a tooltip when given.
    fn render_crumb(
        &self,
        i: usize,
        label: String,
        path: PathBuf,
        full: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = full.is_some();
        h_flex()
            .min_w_0()
            .gap_0p5()
            .when(i > 0, |d| {
                d.child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .flex_none()
                        .text_color(ui::muted()),
                )
            })
            .child(
                div()
                    .id(("explorer-crumb", i))
                    .debug_selector(move || format!("explorer-crumb-{i}"))
                    .min_w_0()
                    .truncate()
                    .px_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(if current { ui::fg() } else { ui::muted() })
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.load(path.clone(), None, window, cx)
                    }))
                    .when_some(full, |d, full| {
                        d.tooltip(move |window, cx| ui::tooltip(full.clone()).build(window, cx))
                    })
                    .child(label),
            )
    }

    /// A list header: "Recent", or the folder shown above its entries.
    fn render_header(&self, recent: bool) -> Stateful<Div> {
        let (id, label) = if recent {
            ("explorer-recent-header", "Recent".to_string())
        } else {
            (
                "explorer-entries-header",
                ui::split_path(&self.display_path(&self.dir)).1,
            )
        };
        h_flex()
            .id(id)
            .debug_selector(move || id.into())
            .w_full()
            .h(px(32.))
            .flex_none()
            .items_end()
            .px_3()
            .pb_1p5()
            .text_size(rems(12. / 16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ui::muted())
            .child(div().min_w_0().truncate().child(label))
    }

    /// Recent folder `i` (also its selectable row): its name, and where it is.
    fn render_recent(&self, i: usize, folder: &Path, cx: &mut Context<Self>) -> Stateful<Div> {
        let (parent, name) = ui::split_path(&self.display_path(folder));
        self.row_frame(
            ("explorer-recent", i),
            format!("explorer-recent-{i}"),
            i,
            cx,
        )
        .child(
            Icon::new(IconName::FolderClock)
                .small()
                .text_color(ui::accent()),
        )
        .child(
            div()
                .flex_none()
                .max_w(relative(0.6))
                .truncate()
                .text_size(px(14.))
                .text_color(ui::fg())
                .child(format!("{name}/")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(ui::muted())
                .child(parent),
        )
    }

    /// A selectable row's frame: selection, hover, click selects and a
    /// double click enters.
    fn row_frame(
        &self,
        id: (&'static str, usize),
        selector: String,
        row: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = row == self.selected;
        h_flex()
            .id(id)
            .debug_selector(move || selector)
            .w_full()
            .h(px(32.))
            .flex_none()
            .px_3()
            .gap_2()
            .rounded_lg()
            .cursor_pointer()
            .when(selected, |d| d.bg(ui::raised()))
            .when(!selected, |d| d.hover(|s| s.bg(ui::surface_hover())))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.selected = row;
                if event.click_count() > 1 {
                    this.enter(row, window, cx);
                }
                cx.notify();
            }))
    }

    /// Entry `i` of the folder, selectable row `row`.
    fn render_row(
        &self,
        row: usize,
        i: usize,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let repo = entry.is_dir && self.repos.contains(&entry.name);
        let icon = match (entry.is_dir, repo) {
            (true, true) => IconName::FolderGit,
            (true, false) => IconName::Folder,
            _ => IconName::File,
        };
        self.row_frame(("explorer-row", i), format!("explorer-row-{i}"), row, cx)
            .child(Icon::new(icon).small().text_color(if entry.is_dir {
                ui::accent()
            } else {
                ui::muted()
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(14.))
                    .text_color(if entry.is_dir { ui::fg() } else { ui::muted() })
                    .child(if entry.is_dir {
                        format!("{}/", entry.name)
                    } else {
                        entry.name.clone()
                    }),
            )
            .when(repo, |d| {
                d.child(div().text_xs().text_color(ui::muted()).child("repo"))
            })
    }

    /// With agents in a WSL distro, the button that crosses trees: to this
    /// computer's folders from the distro's, to the distro's from anywhere
    /// else. On a remote machine, its name instead.
    fn render_switch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(machine) = &self.remote {
            return Some(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .px_1p5()
                    .debug_selector(|| "explorer-machine".into())
                    .text_xs()
                    .text_color(ui::muted())
                    .child(Icon::new(IconName::Server).xsmall())
                    .child(machine.name.clone())
                    .into_any_element(),
            );
        }
        let Backend::Wsl { distro } = &self.backend else {
            return None;
        };
        let (id, icon, label, tooltip) = if self.in_distro() {
            (
                "explorer-windows",
                IconName::Monitor,
                "Windows".to_string(),
                "Browse this computer's folders".to_string(),
            )
        } else {
            (
                "explorer-distro",
                IconName::Server,
                distro.clone(),
                format!("Browse {distro} (WSL), where agents run"),
            )
        };
        Some(
            ActionButton::new(id)
                .ghost()
                .xsmall()
                .flex_none()
                .debug_selector(|| "explorer-switch".into())
                .icon(Icon::new(icon))
                .label(label)
                .tooltip(tooltip)
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.in_distro() {
                        this.go_local_home(window, cx);
                    } else {
                        this.go_distro(window, cx);
                    }
                }))
                .into_any_element(),
        )
    }
}

/// `path` as the remote machine reads it: `/` between its parts, whatever
/// this computer joins them with.
pub(crate) fn remote_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    }
}

/// `dir`'s entries (at most [`MAX_ENTRIES`]) and which folders are git repos.
fn read_dir(dir: &Path) -> std::io::Result<(Vec<Entry>, HashSet<String>)> {
    let mut entries = Vec::new();
    let mut repos = HashSet::new();
    for item in std::fs::read_dir(dir)?.flatten().take(MAX_ENTRIES) {
        let name = item.file_name().to_string_lossy().into_owned();
        // Follow symlinks so a linked folder can be entered.
        let is_dir = item.path().is_dir();
        if is_dir && item.path().join(".git").exists() {
            repos.insert(name.clone());
        }
        entries.push(Entry { name, is_dir });
    }
    Ok((entries, repos))
}

impl Render for ExplorerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = if self.rows() == 0 {
            let text = match (&self.typed, &self.error) {
                (_, Some(error)) => format!("Can't read this folder: {error}"),
                (Some(path), None) => format!("↵ goes to {}", self.display_path(path).display()),
                (None, None) if self.entries.is_empty() => "Empty folder".into(),
                (None, None) => "No matches".into(),
            };
            v_flex()
                .id("explorer-list")
                .flex_1()
                .min_h_0()
                .p_2()
                // Nothing to say before the first folder is read.
                .when(!self.dir.as_os_str().is_empty(), |d| {
                    d.child(
                        div()
                            .py_8()
                            .text_center()
                            .text_sm()
                            .text_color(ui::muted())
                            .child(text),
                    )
                })
                .into_any_element()
        } else {
            // With recent folders: their header, them, the folder's header
            // (when it has entries to show) and its entries.
            let recent = self.recent_shown;
            let len = match recent {
                0 => self.shown.len(),
                _ if self.shown.is_empty() => recent + 1,
                _ => recent + 2 + self.shown.len(),
            };
            uniform_list(
                "explorer-list",
                len,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|at| match at.checked_sub(usize::from(recent > 0)) {
                            _ if recent == 0 => this.render_row(at, at, &this.shown[at], cx),
                            None => this.render_header(true),
                            Some(i) if i < recent => {
                                let folder = this.recent[i].clone();
                                this.render_recent(i, &folder, cx)
                            }
                            Some(i) if i == recent => this.render_header(false),
                            Some(_) => {
                                let i = at - recent - 2;
                                this.render_row(i + recent, i, &this.shown[i], cx)
                            }
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .p_2()
            .track_scroll(&self.scroll)
            .into_any_element()
        };
        let (secondary, alt) = if cfg!(target_os = "macos") {
            ("⌘", "⌥")
        } else {
            ("Ctrl", "Alt")
        };
        let remote = self.remote.as_ref().map(|machine| machine.name.clone());
        let for_tab = !self.pick && self.remote.as_ref().is_some_and(|machine| machine.for_tab);
        let show_in_tab = remote.as_ref().filter(|_| for_tab).map(|name| {
            ActionButton::new("explorer-show-in-tab")
                .primary()
                .xsmall()
                .flex_none()
                .debug_selector(|| "explorer-show-in-tab".into())
                .icon(Icon::new(IconName::Folder))
                .label(crate::shared::language::text(cx, "explorer.show_in_tab"))
                .tooltip(
                    crate::shared::language::text(cx, "explorer.show_in_tab_tip")
                        .replace("{}", name),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.dir.as_os_str().is_empty() {
                        cx.emit(ExplorerEvent::ShowInTab(this.dir.clone()))
                    }
                }))
        });
        let open_here = ActionButton::new("explorer-open-agent");
        // One primary action: showing the folder in the tab, when offered.
        let open_here = if for_tab {
            open_here.ghost()
        } else {
            open_here.primary()
        };
        let open_tip = match &remote {
            _ if self.pick => crate::shared::language::text(cx, "explorer.pick_tip"),
            Some(name) => {
                crate::shared::language::text(cx, "explorer.open_tip_remote").replace("{}", name)
            }
            None => crate::shared::language::text(cx, "explorer.open_tip"),
        };
        let pick = self.pick;
        // Picking, its main action chooses the folder shown.
        let open_here = if pick {
            open_here
                .icon(Icon::new(IconName::Check))
                .label(crate::shared::language::text(cx, "explorer.pick"))
        } else {
            open_here.icon(Icon::new(IconName::Bot)).label("Open here")
        };
        let agent_hint = if pick {
            crate::shared::language::text(cx, "explorer.pick_hint")
        } else {
            "Gentle Shell".to_string()
        };

        let panel = v_flex()
            .id("explorer")
            .debug_selector(|| "explorer".into())
            .w(rems(680. / 16.))
            .h(rems(560. / 16.))
            .max_w_full()
            .max_h_full()
            .rounded_2xl()
            .border_1()
            .border_color(ui::border_strong())
            .bg(ui::screen_bg())
            .shadow_2xl()
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .h(rems(48. / 16.))
                    .flex_none()
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(ui::border())
                    .child(
                        ActionButton::new("explorer-up")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::ArrowUp))
                            .tooltip("Parent folder (-)")
                            .on_click(cx.listener(|this, _, window, cx| this.go_up(window, cx))),
                    )
                    .child(self.render_crumbs(cx))
                    .children(self.render_switch(cx))
                    .children(show_in_tab)
                    .child(
                        open_here
                            .xsmall()
                            .flex_none()
                            .debug_selector(move || {
                                if pick {
                                    "explorer-pick"
                                } else {
                                    "explorer-open-agent"
                                }
                                .into()
                            })
                            .tooltip(open_tip)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.dir.as_os_str().is_empty() {
                                    cx.emit(if this.pick {
                                        ExplorerEvent::Pick(this.dir.clone())
                                    } else {
                                        ExplorerEvent::OpenAgent(this.dir.clone())
                                    })
                                }
                            })),
                    ),
            )
            .child(
                h_flex()
                    .h(px(44.))
                    .flex_none()
                    .px_4()
                    .gap_3()
                    .border_b_1()
                    .border_color(ui::border())
                    .child(Icon::new(IconName::Search).text_color(ui::muted()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .child(Input::new(&self.filter).appearance(false)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .child(
                h_flex()
                    .h(rems(44. / 16.))
                    .flex_none()
                    .px_4()
                    .gap_4()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(
                        ui::hint_row(
                            [
                                ui::hint([ui::kbd("↵")], "enter"),
                                ui::hint([ui::kbd("-")], "parent"),
                                ui::hint([ui::kbd("~")], "home"),
                                ui::hint(
                                    [ui::key_button("explorer-agent", format!("{secondary} ↵"))
                                        .debug_selector(|| "explorer-agent".into())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.open_agent(cx)),
                                        )],
                                    agent_hint,
                                ),
                                ui::hint(
                                    [ui::key_button("explorer-terminal", format!("{alt} ↵"))
                                        .debug_selector(|| "explorer-terminal".into())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.open_terminal(cx)),
                                        )],
                                    "terminal",
                                ),
                            ]
                            .into_iter()
                            .take(if remote.is_some() || pick { 4 } else { 5 }),
                        )
                        .debug_selector(|| "explorer-hints".into()),
                    )
                    .child(ui::hint(
                        [ui::key_button("explorer-close", "esc")
                            .debug_selector(|| "explorer-close".into())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ExplorerEvent::Close)))],
                        "close",
                    )),
            );

        div()
            .id("explorer-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(32.))
            .occlude()
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ExplorerEvent::Close)))
            .child(ui::pop_in(
                "explorer-in",
                div().flex().max_w_full().max_h_full().child(panel),
            ))
    }
}
