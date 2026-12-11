//! An Alacritty terminal painted cell-accurately with GPUI, driven by a
//! local PTY or a relay-owned shell.

mod colors;
mod keys;

pub(crate) use keys::{CONTEXT as KEY_CONTEXT, SendKeystroke, shortcut_catalog};

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{CursorShape, Processor, StdSyncHandler};
use gentle_core::box_drawing::{self, Corner, Piece};
use gentle_core::double_interrupt::{self, DoubleInterrupt, Outcome};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::remote::{self, RelayTerminal, TerminalRecord};
use crate::platform::shell_idle::ShellIdle;
use crate::shared::language;
use crate::shared::ui;

/// Font size and padding in px at 100 %; they follow the interface size.
const FONT_SIZE: f32 = 13.;
const LINE_HEIGHT: f32 = 1.3;
const PADDING: f32 = 10.;

pub(crate) const INITIAL_GRID: (u16, u16) = (24, 80);

/// The terminal's font size: its own chosen size at the interface zoom,
/// independent of the interface font size (which sets the rem).
fn font_size(window: &Window) -> Pixels {
    ui::terminal_px(FONT_SIZE, window.rem_size())
}

/// Events a terminal pane reports to its host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalEvent {
    /// The OSC title changed (or was reset); re-read [`TerminalView::title`].
    TitleChanged,
    /// The shell process exited; the workspace closes the pane.
    Exited,
    /// Ctrl+C twice at an idle prompt: close the pane like ⌘W would.
    CloseRequested,
    /// This computer's shell wrote ([`TerminalView::shell_cwd`] may have
    /// changed: a `cd` prints its prompt), at most once every
    /// [`SHELL_WROTE_EVERY`]; a write within it is told when it is up.
    ShellWrote,
}

/// Forwards PTY/terminal events from the I/O thread to the view.
#[derive(Clone)]
struct Listener {
    events: async_channel::Sender<TermEvent>,
    relay: bool,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        // OSC 52 from a relay is untrusted. Human copy and paste bypass
        // these emulator events and still use the host clipboard.
        if !self.relay
            || !matches!(
                event,
                TermEvent::ClipboardStore(..) | TermEvent::ClipboardLoad(..)
            )
        {
            let _ = self.events.try_send(event);
        }
    }
}

#[derive(Clone, Copy)]
struct TermDims {
    columns: usize,
    lines: usize,
}

impl Dimensions for TermDims {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

/// Where the grid was last painted; shared with the paint closure so mouse
/// events can map pixels to cells.
struct Geometry {
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    dims: TermDims,
}

impl Geometry {
    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.dims.lines as u16,
            num_cols: self.dims.columns as u16,
            cell_width: f32::from(self.cell.width) as u16,
            cell_height: f32::from(self.cell.height) as u16,
        }
    }

    /// Viewport cell under `position`, clamped to the grid, and the cell half.
    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize, Side) {
        let cw = f32::from(self.cell.width).max(1.);
        let ch = f32::from(self.cell.height).max(1.);
        let x = f32::from(position.x - self.origin.x).max(0.);
        let y = f32::from(position.y - self.origin.y).max(0.);
        let col = ((x / cw) as usize).min(self.dims.columns.saturating_sub(1));
        let row = ((y / ch) as usize).min(self.dims.lines.saturating_sub(1));
        let side = if x - col as f32 * cw > cw / 2. {
            Side::Right
        } else {
            Side::Left
        };
        (row, col, side)
    }
}

/// The program and arguments a PTY of this computer runs when no backend
/// runs its shell: [`login_shell`], or a test's shell.
type LocalShell = fn() -> (String, Vec<String>);

// Tests: how many times this thread read a shell's folder from the system.
#[cfg(test)]
thread_local! {
    pub(crate) static SHELL_CWD_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

enum Launch {
    Pty(PathBuf, Option<Vec<String>>, LocalShell),
    Relay(RemoteShell),
}

/// At most how often a shell of this computer that keeps writing tells
/// its pane so ([`TerminalEvent::ShellWrote`]).
const SHELL_WROTE_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

struct RemoteShell {
    machine: String,
    id: String,
    title: SharedString,
    connection: Option<Rc<RelayTerminal>>,
    ending_detached: bool,
}

pub struct TerminalView {
    term: Arc<FairMutex<Term<Listener>>>,
    pty: Option<EventLoopSender>,
    relay: Option<RemoteShell>,
    error: Option<SharedString>,
    focus_handle: FocusHandle,
    cwd: Option<PathBuf>,
    /// The process of this computer's login shell (on Linux and macOS),
    /// whose folder [`Self::shell_cwd`] reads; `None` for a backend's or
    /// another machine's shell, a PTY that didn't start, and on Windows.
    shell: Option<u32>,
    /// Its folder as last read ([`Self::shell_cwd`]).
    shell_folder: Option<PathBuf>,
    _focused: Subscription,
    /// When [`TerminalEvent::ShellWrote`] was last told, and whether a
    /// write waits to be told once [`SHELL_WROTE_EVERY`] is up.
    shell_told: Option<Instant>,
    shell_due: bool,
    osc_title: Option<String>,
    exited: bool,
    geometry: Rc<RefCell<Geometry>>,
    /// The cell measured for a font size and family; measured again when the
    /// interface size or the terminal font changes.
    cell: Option<(Pixels, SharedString, CellMetrics)>,
    selecting: bool,
    scroll_accum: f32,
    /// Dead-key / IME composition in progress.
    marked: Option<String>,
    /// Tells whether the shell is idle at its prompt; `None` when it can't
    /// be told (a backend's shell, a PTY that didn't start), and then a
    /// double Ctrl+C never closes the pane.
    shell_idle: Option<ShellIdle>,
    /// A first Ctrl+C at an idle prompt, waiting for the second.
    double_interrupt: DoubleInterrupt,
    /// Counts the close hints shown, so each one runs its own fade.
    close_hints: u64,
    /// The shell's output repaints at most ~30 times a second.
    stream_pace: ui::StreamPace,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        if let Some(pty) = &self.pty {
            let _ = pty.send(Msg::Shutdown);
        }
    }
}

/// The local login shell: its program and arguments.
#[cfg(unix)]
fn login_shell() -> (String, Vec<String>) {
    let program = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty() && Path::new(s).exists())
        .or_else(|| {
            Path::new("/bin/zsh")
                .exists()
                .then(|| "/bin/zsh".to_string())
        })
        .unwrap_or_else(|| "/bin/sh".to_string());
    (program, vec!["-l".to_string()])
}

/// The local login shell: its program and arguments.
#[cfg(windows)]
fn login_shell() -> (String, Vec<String>) {
    let program = std::env::var("COMSPEC")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "powershell.exe".to_string());
    (program, Vec::new())
}

/// Starts the PTY and its I/O thread. Also a way to ask whether the shell is
/// idle, and its process (Linux and macOS), for the local login shell only:
/// a backend's shell (`wsl.exe`, `ssh`) runs its jobs, in its folders,
/// where this machine can't see them.
fn spawn_pty(
    cwd: &Path,
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    size: WindowSize,
    backend: Option<Vec<String>>,
    local_shell: LocalShell,
) -> anyhow::Result<(EventLoopSender, Option<ShellIdle>, Option<u32>)> {
    // Where the project's agents run, the backend's login shell in the
    // project folder; there the folder is the backend's, so the PTY starts
    // from the user's home here.
    let (shell, working_directory, local) = match backend {
        Some(argv) => (
            tty::Shell::new(argv[0].clone(), argv[1..].to_vec()),
            dirs::home_dir().unwrap_or_else(std::env::temp_dir),
            None,
        ),
        None => {
            let (program, args) = local_shell();
            let working_directory = if cwd.is_dir() {
                cwd.to_path_buf()
            } else {
                dirs::home_dir().unwrap_or_else(|| cwd.to_path_buf())
            };
            (
                tty::Shell::new(program.clone(), args),
                working_directory,
                Some(program),
            )
        }
    };
    let mut env = HashMap::from([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "GentleShell".to_string()),
    ]);
    if local.is_some()
        && let Some(bin) = crate::platform::shims::terminal_bin()
    {
        let inherited = std::env::var_os("PATH");
        let entries = inherited.iter().flat_map(std::env::split_paths);
        if let Ok(path) = std::env::join_paths(entries.chain([bin]))
            && let Ok(path) = path.into_string()
        {
            env.insert("PATH".into(), path);
        }
    }
    // Windows has extra fields (`escape_args`): the update fills them.
    #[allow(clippy::needless_update)]
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut options = tty::Options {
        shell: Some(shell),
        working_directory: Some(working_directory),
        drain_on_exit: true,
        env,
        ..Default::default()
    };
    // A backend's argv carries paths with spaces: quote each argument.
    #[cfg(windows)]
    {
        options.escape_args = true;
    }
    let pty = tty::new(&options, size, 0)?;
    #[cfg(unix)]
    let shell = local.as_ref().map(|_| pty.child().id());
    #[cfg(not(unix))]
    let shell = None;
    let shell_idle = local.and_then(|program| ShellIdle::new(&pty, &program));
    let event_loop = EventLoop::new(term, listener, pty, true, false)?;
    let sender = event_loop.channel();
    event_loop.spawn();
    Ok((sender, shell_idle, shell))
}

fn mono_font() -> Font {
    font(ui::terminal_mono())
}

/// Registers the terminal's key bindings from the app's defaults (like every
/// other feature's `bind_keys`), so a keymap reload rebinds them instead of
/// the first terminal installing them once.
pub(crate) fn bind_keys(cx: &mut App) {
    keys::bind_keys(cx);
}

impl TerminalView {
    pub fn new(cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend = crate::features::backend::terminal(&cwd);
        Self::build(Launch::Pty(cwd, backend, login_shell), window, cx)
    }

    /// The floating shell runs on this computer, independently of where
    /// the workspace runs its agents and terminal panes.
    pub fn new_local(cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(Launch::Pty(cwd, None, login_shell), window, cx)
    }

    /// A shell of this computer in `cwd` that runs `shell` instead of the
    /// user's login shell.
    #[cfg(all(test, unix))]
    pub(crate) fn with_shell(
        cwd: PathBuf,
        shell: LocalShell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(Launch::Pty(cwd, None, shell), window, cx)
    }

    pub(crate) fn new_remote(
        machine: String,
        title: SharedString,
        connection: RelayTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(
            Launch::Relay(RemoteShell {
                machine,
                id: connection.id().to_owned(),
                title,
                connection: Some(Rc::new(connection)),
                ending_detached: false,
            }),
            window,
            cx,
        )
    }

    fn build(launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::unbounded::<TermEvent>();
        let listener = Listener {
            events: tx,
            relay: matches!(launch, Launch::Relay(_)),
        };
        let dims = TermDims {
            columns: INITIAL_GRID.1.into(),
            lines: INITIAL_GRID.0.into(),
        };
        let term = Arc::new(FairMutex::new(Term::new(
            TermConfig::default(),
            &dims,
            listener.clone(),
        )));
        let font_size = font_size(window);
        let metrics = Self::measure_cell(font_size, window);
        let geometry = Geometry {
            origin: Point::default(),
            cell: metrics.size,
            dims,
        };
        let (cwd, relay, pty, shell_idle, error, shell) = match launch {
            Launch::Pty(cwd, backend, local_shell) => match spawn_pty(
                &cwd,
                term.clone(),
                listener,
                geometry.window_size(),
                backend,
                local_shell,
            ) {
                Ok((sender, shell_idle, shell)) => {
                    (Some(cwd), None, Some(sender), shell_idle, None, shell)
                }
                Err(err) => (
                    Some(cwd),
                    None,
                    None,
                    None,
                    Some(SharedString::from(format!(
                        "{} {err}",
                        language::text(cx, "terminal.error.start.prefix")
                    ))),
                    None,
                ),
            },
            Launch::Relay(relay) => {
                Self::read_relay(relay.connection.as_ref().unwrap().incoming(), cx);
                (None, Some(relay), None, None, None, None)
            }
        };

        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let mut batch = vec![event];
                while let Ok(event) = rx.try_recv() {
                    batch.push(event);
                }
                let alive = this.update(cx, |this, cx| {
                    // Output alone repaints at the stream's pace; anything
                    // else (an exit, a title) at once.
                    let output = batch.iter().all(|e| matches!(e, TermEvent::Wakeup));
                    for event in batch {
                        this.on_term_event(event, cx);
                    }
                    if output {
                        ui::repaint_stream(this, |this| &mut this.stream_pace, cx);
                    } else {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let focus_handle = cx.focus_handle();
        Self {
            term,
            pty,
            relay,
            error,
            _focused: cx.on_focus(&focus_handle, window, |this, _, cx| this.on_focused(cx)),
            focus_handle,
            cwd,
            shell,
            shell_folder: None,
            shell_told: None,
            shell_due: false,
            osc_title: None,
            exited: false,
            geometry: Rc::new(RefCell::new(geometry)),
            cell: Some((font_size, ui::terminal_mono(), metrics)),
            selecting: false,
            scroll_accum: 0.,
            marked: None,
            shell_idle,
            double_interrupt: DoubleInterrupt::default(),
            close_hints: 0,
            stream_pace: Default::default(),
        }
    }

    fn read_relay(incoming: async_channel::Receiver<serde_json::Value>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // Escape sequences (including UTF-8) can span output records.
            let mut parser: Processor<StdSyncHandler> = Processor::new();
            loop {
                let received = if let Some(deadline) = parser.sync_timeout().sync_timeout() {
                    let timer = cx
                        .background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now()));
                    smol::future::or(async { Some(incoming.recv().await) }, async {
                        timer.await;
                        None
                    })
                    .await
                } else {
                    Some(incoming.recv().await)
                };
                let alive = this.update(cx, |this, cx| {
                    let Some(relay) = &mut this.relay else {
                        return false;
                    };
                    let Some(connection) = &relay.connection else {
                        return false;
                    };
                    let was_closing = connection.closing();
                    let record = match received {
                        None => {
                            parser.stop_sync(&mut *this.term.lock());
                            cx.notify();
                            return true;
                        }
                        Some(Ok(message)) => connection.record(&message),
                        Some(Err(_)) => {
                            // EOF only detaches. Keep the screen readable.
                            parser.stop_sync(&mut *this.term.lock());
                            relay.connection = None;
                            if was_closing {
                                remote::refresh_terminals(&relay.machine, cx);
                            }
                            cx.notify();
                            return false;
                        }
                    };
                    match record {
                        Ok(Some(TerminalRecord::Output(bytes))) => {
                            parser.advance(&mut *this.term.lock(), &bytes);
                            remote::shell_wrote(&relay.machine, cx);
                            ui::repaint_stream(this, |this| &mut this.stream_pace, cx);
                            return true;
                        }
                        Ok(Some(TerminalRecord::Ended)) => {
                            relay.connection = None;
                            remote::terminal_ended(&relay.machine, &relay.id, cx);
                            this.on_term_event(TermEvent::Exit, cx);
                            cx.notify();
                            return false;
                        }
                        Ok(Some(TerminalRecord::Refused(why))) => {
                            if was_closing && !connection.closing() {
                                remote::refresh_terminals(&relay.machine, cx);
                            }
                            this.error = Some(why.into());
                        }
                        Err(error) => {
                            relay.connection = None;
                            if was_closing {
                                remote::refresh_terminals(&relay.machine, cx);
                            }
                            this.error = Some(error.to_string().into());
                            cx.notify();
                            return false;
                        }
                        Ok(None) => return true,
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn is_remote(&self) -> bool {
        self.relay.is_some()
    }

    pub(crate) fn relay_machine(&self) -> Option<&str> {
        self.relay.as_ref().map(|relay| relay.machine.as_str())
    }

    /// The machine (its key) and the relay's id of the shell this pane
    /// shows from another machine; `None` for a shell of this computer.
    pub(crate) fn relay_terminal(&self) -> Option<(&str, &str)> {
        self.relay
            .as_ref()
            .map(|relay| (relay.machine.as_str(), relay.id.as_str()))
    }

    /// Shell identity survives EOF so its pane and inventory still list once.
    pub(crate) fn follows_terminal(&self, machine: &str, id: &str) -> bool {
        !self.exited
            && self
                .relay
                .as_ref()
                .is_some_and(|relay| relay.machine == machine && relay.id == id)
    }

    pub(crate) fn can_reattach(&self) -> bool {
        !self.exited
            && self
                .relay
                .as_ref()
                .is_some_and(|relay| relay.connection.is_none() && !relay.ending_detached)
    }

    pub(crate) fn end_relay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(relay) = &mut self.relay else {
            return;
        };
        if self.exited || relay.ending_detached {
            return;
        }
        if let Some(connection) = &relay.connection {
            if connection.closing() {
                return;
            }
            self.error = connection.end().err().map(|error| {
                remote::refresh_terminals(&relay.machine, cx);
                error.to_string().into()
            });
        } else {
            // A shell that can't be ended (relay restarted, machine gone) never keeps its pane.
            let title = relay.title.clone();
            let abandon = move |this: &mut Self,
                                error: anyhow::Error,
                                window: &mut Window,
                                cx: &mut Context<Self>| {
                window.push_notification(Notification::warning(format!("{title}: {error}")), cx);
                this.on_term_event(TermEvent::Exit, cx);
            };
            match remote::close_detached_terminal(&relay.machine, &relay.id, cx) {
                Ok(close) => {
                    relay.ending_detached = true;
                    self.error = None;
                    cx.spawn_in(window, async move |this, cx| {
                        let result = close.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if let Some(relay) = &mut this.relay {
                                relay.ending_detached = false;
                            }
                            match result {
                                Ok(()) => this.on_term_event(TermEvent::Exit, cx),
                                Err(error) => abandon(this, error, window, cx),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                Err(error) => abandon(self, error, window, cx),
            }
        }
        cx.notify();
    }

    pub(crate) fn has_pty(&self) -> bool {
        self.pty.is_some()
    }

    /// The folder this computer's login shell worked in when last read
    /// (after it wrote, or when the pane gained focus: never on a draw);
    /// `None` when that can't be told ([`Self::shell`]), before the first
    /// read, or once it has exited.
    pub(crate) fn shell_cwd(&self) -> Option<PathBuf> {
        self.shell_folder.clone().filter(|_| !self.exited)
    }

    /// Read the shell's folder from its process ([`Self::shell_cwd`]);
    /// whether it changed.
    fn read_shell_cwd(&mut self) -> bool {
        let Some(pid) = self.shell.filter(|_| !self.exited) else {
            return false;
        };
        #[cfg(test)]
        SHELL_CWD_READS.with(|reads| reads.set(reads.get() + 1));
        let folder = pi_rpc::process_cwd(pid);
        let changed = folder.is_some() && folder != self.shell_folder;
        if changed {
            self.shell_folder = folder;
        }
        changed
    }

    /// The pane gained focus: this computer's shell's folder is read
    /// again (the docked panels redraw when it moved); another machine's
    /// shell has that machine asked again at its quickest
    /// ([`remote::shell_focused`]).
    fn on_focused(&mut self, cx: &mut Context<Self>) {
        if let Some(relay) = &self.relay {
            remote::shell_focused(&relay.machine, cx);
        } else if self.read_shell_cwd() {
            cx.notify();
        }
    }

    /// This computer's shell wrote: tell [`TerminalEvent::ShellWrote`] now,
    /// or, within [`SHELL_WROTE_EVERY`] of the last time, once it is up (on
    /// the app's clock), so its last `cd` is told; nothing while it writes
    /// nothing.
    fn tell_shell_wrote(&mut self, cx: &mut Context<Self>) {
        if self.shell.is_none() || self.shell_due {
            return;
        }
        let now = cx.background_executor().now();
        let wait = self.shell_told.map_or(std::time::Duration::ZERO, |told| {
            SHELL_WROTE_EVERY.saturating_sub(now.saturating_duration_since(told))
        });
        if wait.is_zero() {
            self.shell_told = Some(now);
            self.read_shell_cwd();
            cx.emit(TerminalEvent::ShellWrote);
            return;
        }
        self.shell_due = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.shell_due = false;
                this.tell_shell_wrote(cx);
            });
        })
        .detach();
    }

    /// Whether a command runs at the shell's prompt, which closing the
    /// terminal (or quitting) stops. A shell this machine can't follow (a
    /// backend's) counts as idle: nothing tells.
    pub fn running_command(&self) -> bool {
        !self.exited && self.shell_idle.as_ref().is_some_and(|shell| !shell.idle())
    }

    /// OSC title if the shell set one, otherwise `user@cwd-leaf`.
    pub fn title(&self) -> SharedString {
        if let Some(title) = self.osc_title.as_ref().filter(|t| !t.trim().is_empty()) {
            return title.clone().into();
        }
        if let Some(relay) = &self.relay {
            return relay.title.clone();
        }
        let cwd = self.cwd.as_deref().unwrap_or_else(|| Path::new(""));
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_default();
        let leaf = cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| cwd.display().to_string());
        if user.is_empty() {
            leaf.into()
        } else {
            format!("{user}@{leaf}").into()
        }
    }

    fn measure_cell(font_size: Pixels, window: &mut Window) -> CellMetrics {
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&mono_font());
        let advance = |c: char| text_system.advance(font_id, font_size, c).ok();
        let width = advance('m').map(|s| s.width).unwrap_or(font_size * 0.6);
        let probes: Vec<Pixels> = MONOSPACE_PROBES
            .iter()
            .filter_map(|&c| advance(c).map(|s| s.width))
            .collect();
        CellMetrics {
            size: size(width, px((f32::from(font_size) * LINE_HEIGHT).round())),
            monospace: same_advance(width, &probes),
        }
    }

    fn cell_size(&mut self, window: &mut Window) -> CellMetrics {
        let font_size = font_size(window);
        let family = ui::terminal_mono();
        match &self.cell {
            Some((measured, measured_family, cell))
                if *measured == font_size && *measured_family == family =>
            {
                *cell
            }
            _ => {
                let cell = Self::measure_cell(font_size, window);
                self.cell = Some((font_size, family, cell));
                cell
            }
        }
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        if let Some(pty) = &self.pty {
            let _ = pty.send(Msg::Input(bytes));
        } else if let Some(connection) = self
            .relay
            .as_ref()
            .and_then(|relay| relay.connection.as_ref())
        {
            let _ = connection.input(&bytes);
        }
    }

    /// Type `text` at the shell's prompt without pressing Enter, once the
    /// login shell has drawn it (the cursor left the origin, then settled), so
    /// the line editor receives it as typed input rather than early typeahead.
    /// Gives up waiting after a few seconds and types anyway.
    pub fn type_when_ready(&self, text: String, cx: &mut Context<Self>) {
        let term = self.term.clone();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let mut last = None;
            let mut steady = 0;
            while started.elapsed() < std::time::Duration::from_secs(6) {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let point = term.lock().grid().cursor.point;
                let moved = point.line.0 > 0 || point.column.0 > 0;
                steady = if moved && last == Some(point) {
                    steady + 1
                } else {
                    0
                };
                last = Some(point);
                if steady >= 3 {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| this.input(text.into_bytes(), cx));
        })
        .detach();
    }

    /// User input: jump back to the live screen, drop the selection, send.
    fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if self.exited {
            return;
        }
        {
            let mut term = self.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.write(bytes);
        cx.notify();
    }

    fn on_term_event(&mut self, event: TermEvent, cx: &mut Context<Self>) {
        match event {
            TermEvent::Title(title) => {
                self.osc_title = Some(title);
                cx.emit(TerminalEvent::TitleChanged);
            }
            TermEvent::ResetTitle => {
                self.osc_title = None;
                cx.emit(TerminalEvent::TitleChanged);
            }
            TermEvent::ClipboardStore(_, text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            TermEvent::ClipboardLoad(_, format) => {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default();
                self.write(format(&text).into_bytes());
            }
            TermEvent::ColorRequest(index, format) => {
                let rgb = colors::for_index(index, self.term.lock().colors());
                self.write(format(rgb).into_bytes());
            }
            TermEvent::PtyWrite(text) => self.write(text.into_bytes()),
            TermEvent::TextAreaSizeRequest(format) => {
                let size = self.geometry.borrow().window_size();
                self.write(format(size).into_bytes());
            }
            TermEvent::ChildExit(_) | TermEvent::Exit => {
                if !self.exited {
                    self.exited = true;
                    cx.emit(TerminalEvent::Exited);
                }
            }
            TermEvent::Wakeup => self.tell_shell_wrote(cx),
            TermEvent::Bell | TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => {}
        }
    }

    /// Copy (⌘C; Ctrl+Shift+C or Ctrl+Insert off macOS): the terminal's
    /// selection to the clipboard.
    fn copy(&mut self, _: &keys::Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.drop_first_interrupt(cx);
        if let Some(text) = self
            .term
            .lock()
            .selection_to_string()
            .filter(|t| !t.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Paste (⌘V; Ctrl+Shift+V or Shift+Insert off macOS, Ctrl+V too on
    /// Windows): the clipboard's text to the shell, bracketed when the
    /// program asked for it.
    fn paste(&mut self, _: &keys::Paste, _: &mut Window, cx: &mut Context<Self>) {
        self.drop_first_interrupt(cx);
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let bytes = if bracketed {
            // Strip ESC so pasted text cannot end the bracket early.
            let body = text.replace('\x1b', "");
            format!("\x1b[200~{body}\x1b[201~").into_bytes()
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        };
        self.input(bytes, cx);
    }

    /// Any key but Ctrl+C drops a first Ctrl+C waiting for its second.
    fn drop_first_interrupt(&mut self, cx: &mut Context<Self>) {
        if self.double_interrupt.reset() {
            cx.notify();
        }
    }

    /// Plain Tab is the shell's completion. The window's Root binds Tab to
    /// focus traversal, but the terminal's own binding outranks it (a deeper
    /// key context), so the key arrives here with the focus still in the pane.
    fn complete(&mut self, _: &keys::Complete, _: &mut Window, cx: &mut Context<Self>) {
        self.shell_key(keys::TAB, cx);
    }

    /// Shift+Tab is the shell's back-tab, the same way: menus and completion
    /// paging inside the shell, not reverse focus traversal.
    fn back_tab(&mut self, _: &keys::BackTab, _: &mut Window, cx: &mut Context<Self>) {
        self.shell_key(keys::BACK_TAB, cx);
    }

    /// A keystroke handed over as an action (the leader pressed twice),
    /// encoded like a key pressed here.
    fn send_keystroke(
        &mut self,
        action: &keys::SendKeystroke,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::key_to_bytes(&action.0, app_cursor) {
            self.shell_key(&bytes, cx);
        }
    }

    /// A key the shell owns, sent once. A composition in progress keeps it,
    /// as it keeps every other key in `on_key_down`.
    fn shell_key(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if self.marked.is_some() {
            cx.propagate();
            return;
        }
        self.input(bytes.to_vec(), cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let interrupt = self.marked.is_none() && keys::is_interrupt(ks);
        if !interrupt {
            self.drop_first_interrupt(cx);
        }
        // Composition in progress or plain text: the input handler delivers it.
        if self.marked.is_some()
            || keys::is_text_input(ks)
            || (cfg!(windows) && keys::altgr_composes(ks, event.prefer_character_input))
        {
            return;
        }
        let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::key_to_bytes(ks, app_cursor) {
            // The interrupt always reaches the shell, the closing press too.
            let outcome = if interrupt {
                self.press_interrupt(event.is_held, cx)
            } else {
                Outcome::Interrupt
            };
            self.input(bytes, cx);
            cx.stop_propagation();
            if outcome == Outcome::Close {
                cx.emit(TerminalEvent::CloseRequested);
            }
        }
    }

    /// A Ctrl+C: at an idle prompt the first one shows the close hint for
    /// [`double_interrupt::WINDOW`] and a second within it closes the pane.
    /// The shell is asked before the interrupt goes out, so a press that
    /// stops a running command never arms the close.
    fn press_interrupt(&mut self, held: bool, cx: &mut Context<Self>) -> Outcome {
        let idle = !held && !self.exited && self.shell_idle.as_ref().is_some_and(ShellIdle::idle);
        let now = Instant::now();
        let outcome = self.double_interrupt.press(now, idle, held);
        if outcome == Outcome::Hint {
            self.close_hints += 1;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(double_interrupt::WINDOW)
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.double_interrupt.armed() == Some(now) {
                        this.double_interrupt.reset();
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
        outcome
    }

    fn grid_point(&self, position: Point<Pixels>) -> (GridPoint, Side) {
        let (row, col, side) = self.geometry.borrow().cell_at(position);
        let offset = self.term.lock().grid().display_offset() as i32;
        (GridPoint::new(Line(row as i32 - offset), Column(col)), side)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let (point, side) = self.grid_point(event.position);
        let mut term = self.term.lock();
        match term.selection.as_mut() {
            Some(selection) if event.modifiers.shift => selection.update(point, side),
            _ => {
                let ty = match event.click_count {
                    2 => SelectionType::Semantic,
                    n if n >= 3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                term.selection = Some(Selection::new(ty, point, side));
            }
        }
        drop(term);
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let (point, side) = self.grid_point(event.position);
        if let Some(selection) = self.term.lock().selection.as_mut() {
            selection.update(point, side);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            term.selection = None;
        }
        drop(term);
        cx.notify();
    }

    fn on_scroll_event(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line_height = f32::from(self.cell_size(window).size.height).max(1.);
        self.scroll_accum += f32::from(event.delta.pixel_delta(px(line_height)).y);
        let lines = (self.scroll_accum / line_height).trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_accum -= lines as f32 * line_height;
        let mode = *self.term.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE) {
            let (row, col, _) = self.geometry.borrow().cell_at(event.position);
            let button = if lines > 0 { 64 } else { 65 };
            let report = format!("\x1b[<{button};{};{}M", col + 1, row + 1);
            self.write(report.repeat(lines.unsigned_abs() as usize).into_bytes());
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let app_cursor = mode.contains(TermMode::APP_CURSOR);
            let arrow = match (lines > 0, app_cursor) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            self.write(arrow.repeat(lines.unsigned_abs() as usize).into_bytes());
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    /// Pixel bounds of the cursor cell, for IME candidate windows.
    fn cursor_bounds(&self) -> Bounds<Pixels> {
        let geometry = self.geometry.borrow();
        let term = self.term.lock();
        let point = term.grid().cursor.point;
        let row = point.line.0 + term.grid().display_offset() as i32;
        let origin = geometry.origin
            + gpui_kit::point(
                geometry.cell.width * point.column.0 as f32,
                geometry.cell.height * row.max(0) as f32,
            );
        Bounds::new(origin, geometry.cell)
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.as_ref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        self.input(text.as_bytes().to_vec(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.cursor_bounds())
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

// ── Painting ───────────────────────────────────────────────────────────────

/// The terminal cell and whether the font fills it evenly. A font that isn't
/// monospace (a proportional fallback, or the user's choice) still gets every
/// glyph on its cell, painted one by one.
#[derive(Clone, Copy)]
struct CellMetrics {
    size: Size<Pixels>,
    monospace: bool,
}

/// Narrow, wide and punctuation glyphs whose advances differ in any
/// proportional font.
const MONOSPACE_PROBES: [char; 3] = ['i', 'W', '.'];

/// Whether every probed advance matches the cell width (within rounding).
fn same_advance(width: Pixels, probes: &[Pixels]) -> bool {
    let width = f32::from(width);
    let tolerance = (width * 0.01).max(0.01);
    probes
        .iter()
        .all(|probe| (f32::from(*probe) - width).abs() <= tolerance)
}

/// A horizontal run of text painted from one origin.
struct Batch {
    row: usize,
    col: usize,
    text: String,
    runs: Vec<TextRun>,
    /// Undecorated spaces seen after the last glyph; only materialized when
    /// another glyph follows on the same row.
    pending_spaces: usize,
    next_col: usize,
    ascii: bool,
}

struct CursorPaint {
    bounds: Bounds<Pixels>,
    shape: CursorShape,
    focused: bool,
}

struct Frame {
    backgrounds: Vec<(Bounds<Pixels>, Hsla)>,
    batches: Vec<Batch>,
    /// Box-drawing glyphs the terminal draws itself (row, col, glyph, color),
    /// so their lines join across rows at any line spacing.
    boxes: Vec<(usize, usize, char, Hsla)>,
    cursor: Option<CursorPaint>,
    origin: Point<Pixels>,
    cell: Size<Pixels>,
}

impl Frame {
    /// Where a batch is painted: always on its cell of the grid.
    fn batch_origin(&self, batch: &Batch) -> Point<Pixels> {
        self.origin
            + gpui_kit::point(
                self.cell.width * batch.col as f32,
                self.cell.height * batch.row as f32,
            )
    }
}

#[derive(Clone, PartialEq)]
struct RunStyle {
    color: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    undercurl: bool,
    strike: bool,
}

impl RunStyle {
    fn run(&self, len: usize) -> TextRun {
        let mut font = mono_font();
        if self.bold {
            font.weight = FontWeight::BOLD;
        }
        if self.italic {
            font.style = FontStyle::Italic;
        }
        TextRun {
            len,
            font,
            color: self.color,
            background_color: None,
            underline: (self.underline || self.undercurl).then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(self.color),
                wavy: self.undercurl,
            }),
            strikethrough: self.strike.then(|| StrikethroughStyle {
                thickness: px(1.),
                color: Some(self.color),
            }),
        }
    }

    fn matches(&self, run: &TextRun) -> bool {
        run.color == self.color
            && (run.font.weight == FontWeight::BOLD) == self.bold
            && (run.font.style == FontStyle::Italic) == self.italic
            && run.underline.is_some() == (self.underline || self.undercurl)
            && run.underline.is_some_and(|u| u.wavy) == self.undercurl
            && run.strikethrough.is_some() == self.strike
    }
}

impl Batch {
    fn new(row: usize, col: usize, ascii: bool) -> Self {
        Self {
            row,
            col,
            text: String::new(),
            runs: Vec::new(),
            pending_spaces: 0,
            next_col: col,
            ascii,
        }
    }

    fn push(&mut self, text: &str, style: &RunStyle, width: usize) {
        if self.pending_spaces > 0 {
            // Blank cells between glyphs: never underlined or struck through.
            let plain = RunStyle {
                underline: false,
                undercurl: false,
                strike: false,
                ..style.clone()
            };
            self.text
                .extend(std::iter::repeat_n(' ', self.pending_spaces));
            self.push_run(self.pending_spaces, &plain);
            self.next_col += self.pending_spaces;
            self.pending_spaces = 0;
        }
        self.text.push_str(text);
        self.push_run(text.len(), style);
        self.next_col += width;
    }

    /// The last `len` bytes of text drawn in `style`.
    fn push_run(&mut self, len: usize, style: &RunStyle) {
        match self.runs.last_mut() {
            Some(last) if style.matches(last) => last.len += len,
            _ => self.runs.push(style.run(len)),
        }
    }
}

fn build_frame(
    term: &Term<Listener>,
    origin: Point<Pixels>,
    metrics: CellMetrics,
    focused: bool,
) -> Frame {
    let cell = metrics.size;
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let mut palette = colors::FrameColors::new(content.colors);
    let selection = content.selection;
    let cursor = content.cursor;
    let cursor_visible = cursor.shape != CursorShape::Hidden;
    let solid_cursor = focused && cursor_visible && cursor.shape == CursorShape::Block;
    let selection_bg = {
        let mut c = ui::petal();
        c.a = 0.32;
        c
    };
    let cursor_text = colors::hsla(colors::background_default());

    let mut frame = Frame {
        backgrounds: Vec::new(),
        batches: Vec::new(),
        boxes: Vec::new(),
        cursor: None,
        origin,
        cell,
    };
    let mut bg_run: Option<(usize, usize, usize, Hsla)> = None; // row, start col, end col, color
    let mut batch: Option<Batch> = None;
    let cell_origin = |row: usize, col: usize| {
        origin + gpui_kit::point(cell.width * col as f32, cell.height * row as f32)
    };

    let flush_bg = |frame: &mut Frame, run: Option<(usize, usize, usize, Hsla)>| {
        if let Some((row, start, end, color)) = run {
            let bounds = Bounds::new(
                cell_origin(row, start),
                size(cell.width * (end - start) as f32, cell.height),
            );
            frame.backgrounds.push((bounds, color));
        }
    };

    for indexed in content.display_iter {
        let point = indexed.point;
        let cell_ref = indexed.cell;
        let flags = cell_ref.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let row = (point.line.0 + offset).max(0) as usize;
        let col = point.column.0;
        let width = if flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };

        let mut fg = palette.foreground(cell_ref.fg, flags.contains(Flags::DIM));
        let mut bg = palette.background(cell_ref.bg);
        if flags.contains(Flags::INVERSE) {
            let new_bg = fg;
            fg = bg.unwrap_or(cursor_text);
            bg = Some(new_bg);
        }
        if selection.is_some_and(|s| s.contains(point)) {
            bg = Some(selection_bg);
        }
        let is_cursor = cursor_visible && point == cursor.point;
        if is_cursor {
            let row_px = cell_origin(row, col);
            frame.cursor = Some(CursorPaint {
                bounds: Bounds::new(row_px, size(cell.width * width as f32, cell.height)),
                shape: cursor.shape,
                focused,
            });
            if solid_cursor {
                fg = cursor_text;
            }
        }
        if flags.contains(Flags::HIDDEN) {
            fg.a = 0.;
        }

        // Backgrounds, merged per row.
        match (&mut bg_run, bg) {
            (Some((r, _, end, color)), Some(c)) if *r == row && *end == col && *color == c => {
                *end = col + width
            }
            (_, Some(c)) => {
                flush_bg(&mut frame, bg_run.take());
                bg_run = Some((row, col, col + width, c));
            }
            (_, None) => flush_bg(&mut frame, bg_run.take()),
        }

        // Text.
        let decorated = flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        let c = cell_ref.c;
        let blank = (c == ' ' || c == '\0' || c == '\t') && !decorated;
        let contiguous = batch
            .as_ref()
            .is_some_and(|b| b.row == row && b.next_col + b.pending_spaces == col);
        if blank {
            if let Some(b) = batch.as_mut().filter(|_| contiguous) {
                b.pending_spaces += width;
            }
            continue;
        }
        if width == 1
            && !decorated
            && cell_ref.zerowidth().is_none()
            && box_drawing::is_box_drawing(c)
        {
            frame.boxes.push((row, col, c, fg));
            continue;
        }
        // A cell's text on the stack; only one with combining marks
        // allocates.
        let c = if c == '\0' { ' ' } else { c };
        let mut utf8 = [0u8; 4];
        let combined: String;
        let text: &str = match cell_ref.zerowidth() {
            None => c.encode_utf8(&mut utf8),
            Some(zerowidth) => {
                combined = std::iter::once(c)
                    .chain(zerowidth.iter().copied())
                    .collect();
                &combined
            }
        };
        let ascii = text.is_ascii() && width == 1;
        let style = RunStyle {
            color: fg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline: flags.intersects(
                Flags::UNDERLINE
                    | Flags::DOUBLE_UNDERLINE
                    | Flags::DOTTED_UNDERLINE
                    | Flags::DASHED_UNDERLINE,
            ),
            undercurl: flags.contains(Flags::UNDERCURL),
            strike: flags.contains(Flags::STRIKEOUT),
        };
        // Non-ASCII glyphs (wide chars, box drawing, fallback fonts) get their
        // own origin so they never push the rest of the row off the grid; with
        // a font that isn't monospace, every glyph does.
        let joins =
            metrics.monospace && contiguous && ascii && batch.as_ref().is_some_and(|b| b.ascii);
        if !joins {
            if let Some(done) = batch.take() {
                frame.batches.push(done);
            }
            batch = Some(Batch::new(row, col, ascii));
        }
        if let Some(b) = batch.as_mut() {
            b.push(text, &style, width);
        }
    }
    flush_bg(&mut frame, bg_run.take());
    if let Some(done) = batch.take() {
        frame.batches.push(done);
    }
    frame
}

fn paint_frame(
    frame: Frame,
    bounds: Bounds<Pixels>,
    font_size: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let cursor_color = ui::petal_active();
    // One layer for the grid: a screen of text is thousands of glyphs, and
    // each took its own place in the window's draw order on every frame
    // the shell wrote. Within it backgrounds still go under the text.
    window.paint_layer(bounds, |window| {
        for (bounds, color) in &frame.backgrounds {
            window.paint_quad(fill(*bounds, *color));
        }
        if let Some(cursor) = frame
            .cursor
            .as_ref()
            .filter(|c| c.focused && c.shape == CursorShape::Block)
        {
            window.paint_quad(quad(
                cursor.bounds,
                px(2.),
                cursor_color,
                px(0.),
                transparent_black(),
                BorderStyle::default(),
            ));
        }
        let text_system = window.text_system().clone();
        for batch in &frame.batches {
            let origin = frame.batch_origin(batch);
            let line =
                text_system.shape_line(batch.text.clone().into(), font_size, &batch.runs, None);
            let _ = line.paint(origin, frame.cell.height, TextAlign::Left, None, window, cx);
        }
        paint_boxes(&frame, font_size, window);
    });
    if let Some(cursor) = frame.cursor {
        let b = cursor.bounds;
        match (cursor.focused, cursor.shape) {
            (true, CursorShape::Block) | (_, CursorShape::Hidden) => {}
            (true, CursorShape::Beam) => {
                window.paint_quad(fill(
                    Bounds::new(b.origin, size(px(2.), b.size.height)),
                    cursor_color,
                ));
            }
            (true, CursorShape::Underline) => {
                let origin = b.origin + gpui_kit::point(px(0.), b.size.height - px(2.));
                window.paint_quad(fill(
                    Bounds::new(origin, size(b.size.width, px(2.))),
                    cursor_color,
                ));
            }
            _ => {
                window.paint_quad(outline(b, cursor_color, BorderStyle::default()));
            }
        }
    }
}

/// Paints the box-drawing glyphs as quads that fill their cells, 1 px thick
/// at 100 % (heavy ones twice that).
fn paint_boxes(frame: &Frame, font_size: Pixels, window: &mut Window) {
    let light = (f32::from(font_size) / FONT_SIZE).round().max(1.);
    let (width, height) = (f32::from(frame.cell.width), f32::from(frame.cell.height));
    for &(row, col, c, color) in &frame.boxes {
        let origin = frame.origin
            + gpui_kit::point(
                frame.cell.width * col as f32,
                frame.cell.height * row as f32,
            );
        let bounds = |r: box_drawing::Rect| {
            Bounds::new(
                origin + gpui_kit::point(px(r.x), px(r.y)),
                size(px(r.w), px(r.h)),
            )
        };
        box_drawing::pieces(c, width, height, light, |piece| match piece {
            Piece::Fill(rect) => window.paint_quad(fill(bounds(rect), color)),
            Piece::Arc {
                rect,
                corner,
                thickness,
                radius,
            } => {
                let (t, r, zero) = (px(thickness), px(radius), px(0.));
                let (radii, edges) = match corner {
                    Corner::TopLeft => ((r, zero, zero, zero), (t, zero, zero, t)),
                    Corner::TopRight => ((zero, r, zero, zero), (t, t, zero, zero)),
                    Corner::BottomRight => ((zero, zero, r, zero), (zero, t, t, zero)),
                    Corner::BottomLeft => ((zero, zero, zero, r), (zero, zero, t, t)),
                };
                window.paint_quad(quad(
                    bounds(rect),
                    Corners {
                        top_left: radii.0,
                        top_right: radii.1,
                        bottom_right: radii.2,
                        bottom_left: radii.3,
                    },
                    transparent_black(),
                    Edges {
                        top: edges.0,
                        right: edges.1,
                        bottom: edges.2,
                        left: edges.3,
                    },
                    color,
                    BorderStyle::default(),
                ));
            }
        });
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("TerminalView");
        let metrics = self.cell_size(window);
        let cell = metrics.size;
        let font_size = font_size(window);
        let focused = self.focus_handle.is_focused(window);
        self.term.lock().is_focused = focused;
        let term = self.term.clone();
        let pty = self.pty.clone();
        let relay = self
            .relay
            .as_ref()
            .and_then(|relay| relay.connection.as_ref());
        let relay_resize = relay.map(Rc::downgrade);
        let relay_closing = relay.is_some_and(|connection| connection.closing())
            || self
                .relay
                .as_ref()
                .is_some_and(|shell| shell.ending_detached);
        let relay_detached =
            self.relay.is_some() && relay.is_none() && !self.exited && !relay_closing;
        let menu_entity = cx.entity().downgrade();
        let geometry = self.geometry.clone();
        let focus_handle = self.focus_handle.clone();
        let entity = cx.entity();

        let grid = canvas(
            move |bounds, _window, _cx| {
                let columns = ((bounds.size.width / cell.width).floor() as usize).max(2);
                let lines = ((bounds.size.height / cell.height).floor() as usize).max(1);
                let mut geometry = geometry.borrow_mut();
                geometry.origin = bounds.origin;
                geometry.cell = cell;
                let resized = geometry.dims.columns != columns || geometry.dims.lines != lines;
                let mut term = term.lock();
                if resized {
                    geometry.dims = TermDims { columns, lines };
                    term.resize(geometry.dims);
                    if let Some(pty) = &pty {
                        let _ = pty.send(Msg::Resize(geometry.window_size()));
                    }
                }
                if let Some(connection) = relay_resize.as_ref().and_then(std::rc::Weak::upgrade) {
                    let size = geometry.window_size();
                    let _ = connection.resize(size.num_lines, size.num_cols);
                }
                build_frame(&term, bounds.origin, metrics, focused)
            },
            move |bounds, frame, window, cx| {
                window.handle_input(&focus_handle, ElementInputHandler::new(bounds, entity), cx);
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    paint_frame(frame, bounds, font_size, window, cx)
                });
            },
        )
        .size_full();

        let terminal = div()
            .id("terminal")
            .debug_selector(|| "terminal-input".into())
            .key_context(keys::CONTEXT)
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .p(rems(PADDING / 16.))
            .font_family(ui::terminal_mono())
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(Self::back_tab))
            .on_action(cx.listener(Self::send_keystroke))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll_event))
            .child(grid)
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .debug_selector(|| "terminal-spawn-error".into())
                        .absolute()
                        .top(rems(PADDING / 16.))
                        .left(rems(PADDING / 16.))
                        .right(rems(PADDING / 16.))
                        .child(
                            ui::well_box()
                                .text_size(rems(12. / 16.))
                                .text_color(ui::danger())
                                .child(error),
                        ),
                )
            })
            .when(self.exited || relay_detached || relay_closing, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom(rems(PADDING / 16.))
                        .right(rems(PADDING / 16.))
                        .child(ui::chip(
                            language::text(
                                cx,
                                if relay_detached {
                                    "terminal.relay.detached"
                                } else if relay_closing {
                                    "terminal.relay.ending"
                                } else {
                                    "terminal.exited"
                                },
                            ),
                            ui::faint(),
                        )),
                )
            })
            .when(self.double_interrupt.armed().is_some(), |this| {
                // In the interface's font: the terminal's draws ⌃ as ^.
                this.child(
                    div()
                        .absolute()
                        .bottom(rems(PADDING / 16.))
                        .right(rems(PADDING / 16.))
                        .child(ui::close_hint(
                            self.close_hints,
                            ui::close_hint_text(cx).into(),
                            cx.theme().font_family.clone(),
                        )),
                )
            });
        if self.relay.is_some() && !self.exited {
            terminal
                .context_menu(move |menu, _, cx| {
                    let entity = menu_entity.clone();
                    menu.item(
                        PopupMenuItem::new(language::text(cx, "terminal.relay.end"))
                            .disabled(relay_closing)
                            .on_click(move |_, window, cx| {
                                let _ = entity.update(cx, |this, cx| this.end_relay(window, cx));
                            }),
                    )
                })
                .into_any_element()
        } else {
            terminal.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CellMetrics, Geometry, Listener, TermDims, build_frame, same_advance};
    use alacritty_terminal::index::Side;
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
    use gpui_kit::{point, px, size};

    /// A window showing the terminal `build` makes, and the number of
    /// [`super::TerminalEvent::ShellWrote`] it told so far.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn told_view(
        cx: &mut gpui::TestAppContext,
        build: impl FnOnce(
            &mut gpui_kit::Window,
            &mut gpui_kit::Context<super::TerminalView>,
        ) -> super::TerminalView,
    ) -> (
        gpui_kit::Entity<super::TerminalView>,
        gpui_kit::VisualTestContext,
        std::rc::Rc<std::cell::Cell<usize>>,
        gpui_kit::Subscription,
    ) {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(build);
        let mut cx = cx.clone();
        let told = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = told.clone();
        let subscription = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event, _| {
                if *event == super::TerminalEvent::ShellWrote {
                    count.set(count.get() + 1);
                }
            })
        });
        (view, cx, told, subscription)
    }

    /// The PTY says it read output, as for each batch the shell writes.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn wake(view: &gpui_kit::Entity<super::TerminalView>, cx: &mut gpui_kit::VisualTestContext) {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.on_term_event(alacritty_terminal::event::Event::Wakeup, cx)
            })
        });
        cx.run_until_parked();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn silent_shell() -> (String, Vec<String>) {
        (
            "/bin/sh".to_string(),
            vec!["-c".to_string(), "exec sleep 30".to_string()],
        )
    }

    /// A shell of this computer that writes is told at once; what it
    /// writes within the second after is told once, when the second is up
    /// (on the app's clock); nothing while it writes nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[gpui::test]
    fn a_local_shells_writes_are_told_at_most_once_a_second(cx: &mut gpui::TestAppContext) {
        use std::time::Duration;

        let dir = std::env::temp_dir();
        let (view, mut cx, told, _subscription) = told_view(cx, |window, cx| {
            super::TerminalView::with_shell(dir, silent_shell, window, cx)
        });
        wake(&view, &mut cx);
        assert_eq!(told.get(), 1, "not told at once");
        wake(&view, &mut cx);
        wake(&view, &mut cx);
        cx.executor().advance_clock(Duration::from_millis(999));
        cx.run_until_parked();
        assert_eq!(told.get(), 1, "told again within the second");
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        assert_eq!(told.get(), 2, "the write within the second was lost");
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(told.get(), 2, "told while it wrote nothing");
    }

    /// Neither a backend's shell nor another machine's tells it wrote:
    /// their folders aren't this computer's.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[gpui::test]
    fn only_a_shell_of_this_computer_tells_it_wrote(cx: &mut gpui::TestAppContext) {
        use std::net::{TcpListener, TcpStream};
        use std::time::Duration;

        use pi_rpc::remote::{Connection, Stream};

        let (backend, mut backend_cx, backend_told, _backend) = told_view(cx, |window, cx| {
            let argv = vec!["/bin/sh".into(), "-c".into(), "exec sleep 30".into()];
            let launch = super::Launch::Pty(std::env::temp_dir(), Some(argv), super::login_shell);
            super::TerminalView::build(launch, window, cx)
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let desktop = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        let connection = Connection::plain(Stream::Tcp(desktop), "relay".into()).unwrap();
        let (relay, mut relay_cx, relay_told, _relay) = told_view(cx, |window, cx| {
            let terminal = crate::features::remote::RelayTerminal::for_test(connection, "shell");
            super::TerminalView::new_remote("box".into(), "box".into(), terminal, window, cx)
        });
        for _ in 0..3 {
            wake(&backend, &mut backend_cx);
            wake(&relay, &mut relay_cx);
        }
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!((backend_told.get(), relay_told.get()), (0, 0));
    }

    /// A shell of this computer that moved while writing nothing is read
    /// again when its pane gains focus, not before.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[gpui::test]
    fn a_local_shells_folder_is_read_again_on_focus(cx: &mut gpui::TestAppContext) {
        use std::time::{Duration, Instant};

        use gpui_kit::Focusable as _;

        let dir = std::env::temp_dir().join(format!(
            "gentle-shell-focus-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let moved = dir.join("moved");
        std::fs::create_dir_all(&moved).unwrap();
        let opened = dir.clone();
        let (view, mut cx, _, _subscription) = told_view(cx, |window, cx| {
            let shell = || {
                let script = "cd moved && exec sleep 30";
                ("/bin/sh".to_string(), vec!["-c".to_string(), script.into()])
            };
            super::TerminalView::with_shell(opened, shell, window, cx)
        });
        let expected = moved.canonicalize().unwrap();
        let pid = view.read_with(&cx, |view, _| view.shell.unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        while pi_rpc::process_cwd(pid).as_ref() != Some(&expected) {
            assert!(Instant::now() < deadline, "the shell never moved");
            std::thread::sleep(Duration::from_millis(20));
        }
        cx.run_until_parked();
        let before = view.read_with(&cx, |view, _| view.shell_cwd());
        cx.update(|window, cx| {
            window.activate_window();
            view.focus_handle(cx).focus(window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        let after = view.read_with(&cx, |view, _| view.shell_cwd());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(before, None, "read before it wrote or was focused");
        assert_eq!(after, Some(expected));
    }

    /// The process a PTY of this computer keeps for its shell is the shell
    /// that reads what is typed: a `cd` typed there moves it. A backend's
    /// shell keeps none (its folders are the backend's).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_local_ptys_process_is_the_shell_typed_into() {
        use std::borrow::Cow;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use alacritty_terminal::event::WindowSize;
        use alacritty_terminal::event_loop::Msg;
        use alacritty_terminal::sync::FairMutex;

        let dir = std::env::temp_dir().join(format!("gentle-pty-cwd-{}", std::process::id()));
        let moved = dir.join("moved");
        std::fs::create_dir_all(&moved).unwrap();
        let size = WindowSize {
            num_lines: 4,
            num_cols: 20,
            cell_width: 8,
            cell_height: 16,
        };
        let spawn = |backend: Option<Vec<String>>| {
            let (events, _rx) = async_channel::unbounded();
            let listener = Listener {
                events,
                relay: false,
            };
            let dims = TermDims {
                columns: 20,
                lines: 4,
            };
            let term = Term::new(Config::default(), &dims, listener.clone());
            let shell = || ("/bin/sh".to_string(), Vec::new());
            let term = Arc::new(FairMutex::new(term));
            super::spawn_pty(&dir, term, listener, size, backend, shell).unwrap()
        };
        let (local, _, pid) = spawn(None);
        let pid = pid.expect("the local shell's process");
        local
            .send(Msg::Input(Cow::Borrowed(b"cd moved\n")))
            .unwrap();
        let expected = moved.canonicalize().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut found = pi_rpc::process_cwd(pid);
        while found.as_ref() != Some(&expected) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            found = pi_rpc::process_cwd(pid);
        }
        let backend = vec!["/bin/sh".into(), "-c".into(), "exec sleep 30".into()];
        let (remote, _, none) = spawn(Some(backend));
        let _ = local.send(Msg::Shutdown);
        let _ = remote.send(Msg::Shutdown);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(expected));
        assert_eq!(none, None);
    }

    fn term_with(bytes: &[u8]) -> Term<Listener> {
        let (tx, _rx) = async_channel::unbounded();
        let mut term = Term::new(
            Config::default(),
            &TermDims {
                columns: 20,
                lines: 4,
            },
            Listener {
                events: tx,
                relay: false,
            },
        );
        let mut parser: Processor<StdSyncHandler> = Processor::new();
        parser.advance(&mut term, bytes);
        term
    }

    #[test]
    fn relay_terminal_blocks_both_clipboard_events_but_keeps_emulator_replies() {
        use alacritty_terminal::event::Event;
        use alacritty_terminal::term::Osc52;

        for relay in [true, false] {
            let (events, rx) = async_channel::unbounded();
            // Exercise both clipboard events even if the default config allows only one.
            let config = Config {
                osc52: Osc52::CopyPaste,
                ..Default::default()
            };
            let dims = TermDims {
                columns: 20,
                lines: 4,
            };
            let mut term = Term::new(config, &dims, Listener { events, relay });
            let mut parser: Processor<StdSyncHandler> = Processor::new();
            for record in [
                b"x\x1b]5".as_slice(),
                b"2;c;SGk=\x07\x1b]52;c;?",
                b"\x07\x1b[",
                b"6n",
            ] {
                parser.advance(&mut term, record);
            }
            let mut stored = Vec::new();
            let mut loaded = 0;
            let mut replies = Vec::new();
            while let Ok(event) = rx.try_recv() {
                match event {
                    Event::ClipboardStore(_, text) => stored.push(text),
                    Event::ClipboardLoad(..) => loaded += 1,
                    Event::PtyWrite(text) => replies.push(text),
                    _ => {}
                }
            }
            if relay {
                assert!(stored.is_empty());
                assert_eq!(loaded, 0);
            } else {
                assert_eq!(stored, ["Hi"]);
                assert_eq!(loaded, 1);
            }
            assert_eq!(replies, ["\x1b[1;2R"]);
        }
    }

    fn cell(monospace: bool) -> CellMetrics {
        CellMetrics {
            size: size(px(8.), px(16.)),
            monospace,
        }
    }

    #[test]
    fn frame_batches_keep_glyphs_on_the_grid() {
        let term = term_with("\x1b[4mab\x1b[0m  cd 日x\r\n\x1b[41m  \x1b[0m".as_bytes());
        let frame = build_frame(&term, point(px(0.), px(0.)), cell(true), true);
        let batches: Vec<_> = frame
            .batches
            .iter()
            .map(|b| (b.row, b.col, b.text.as_str()))
            .collect();
        assert_eq!(batches, vec![(0, 0, "ab  cd"), (0, 7, "日"), (0, 9, "x")]);
        // Underline stops at the glyphs; the gap is a plain run.
        let first = &frame.batches[0].runs;
        assert_eq!(first.iter().map(|r| r.len).collect::<Vec<_>>(), vec![2, 4]);
        assert!(first[0].underline.is_some() && first[1].underline.is_none());
        // One merged red background quad on row 1, two cells wide.
        assert_eq!(frame.backgrounds.len(), 1);
        let (bounds, _) = frame.backgrounds[0];
        assert_eq!((bounds.origin.y, bounds.size.width), (px(16.), px(16.)));
        // Cursor sits after the background on row 1.
        let cursor = frame.cursor.expect("cursor");
        assert_eq!(cursor.bounds.origin, point(px(16.), px(16.)));
    }

    #[test]
    fn proportional_font_paints_each_glyph_on_its_cell() {
        let term = term_with("\x1b[4mab\x1b[0m  cd 日x\r\n\x1b[41m  \x1b[0m".as_bytes());
        let frame = build_frame(&term, point(px(0.), px(0.)), cell(false), true);
        let batches: Vec<_> = frame
            .batches
            .iter()
            .map(|b| (b.row, b.col, b.text.as_str(), frame.batch_origin(b).x))
            .collect();
        assert_eq!(
            batches,
            vec![
                (0, 0, "a", px(0.)),
                (0, 1, "b", px(8.)),
                (0, 4, "c", px(32.)),
                (0, 5, "d", px(40.)),
                (0, 7, "日", px(56.)),
                (0, 9, "x", px(72.)),
            ]
        );
        // The gaps between glyphs aren't painted as text, so never underlined.
        assert!(
            frame.batches[..2]
                .iter()
                .all(|b| b.runs.len() == 1 && b.runs[0].len == 1 && b.runs[0].underline.is_some())
        );
        // Backgrounds and the cursor stay on the grid as with a monospace font.
        assert_eq!(frame.backgrounds.len(), 1);
        let cursor = frame.cursor.expect("cursor");
        assert_eq!(cursor.bounds.origin, point(px(16.), px(16.)));
    }

    #[test]
    fn box_drawing_is_painted_by_the_terminal_and_text_stays_on_the_grid() {
        let term = term_with("╭─╮\r\n│a│\r\n\x1b[4m─\x1b[0m═".as_bytes());
        let frame = build_frame(&term, point(px(0.), px(0.)), cell(true), true);
        let boxes: Vec<_> = frame.boxes.iter().map(|b| (b.0, b.1, b.2)).collect();
        assert_eq!(
            boxes,
            vec![
                (0, 0, '╭'),
                (0, 1, '─'),
                (0, 2, '╮'),
                (1, 0, '│'),
                (1, 2, '│'),
            ]
        );
        // An underlined line and a double line keep the font.
        let batches: Vec<_> = frame
            .batches
            .iter()
            .map(|b| (b.row, b.col, b.text.as_str()))
            .collect();
        assert_eq!(batches, vec![(1, 1, "a"), (2, 0, "─"), (2, 1, "═")]);
    }

    #[test]
    fn monospace_needs_every_probe_to_match_the_cell() {
        assert!(same_advance(px(8.4), &[px(8.4), px(8.4), px(8.4)]));
        assert!(same_advance(px(8.4), &[px(8.401), px(8.399), px(8.4)]));
        assert!(!same_advance(px(9.), &[px(3.), px(11.), px(3.5)]));
        assert!(!same_advance(px(8.4), &[px(8.4), px(9.), px(8.4)]));
    }

    #[test]
    fn mouse_positions_map_to_clamped_cells() {
        let geometry = Geometry {
            origin: point(px(10.), px(10.)),
            cell: size(px(8.), px(17.)),
            dims: TermDims {
                columns: 80,
                lines: 24,
            },
        };
        assert!(matches!(
            geometry.cell_at(point(px(10.), px(10.))),
            (0, 0, Side::Left)
        ));
        assert!(matches!(
            geometry.cell_at(point(px(10. + 8. * 3. + 6.), px(10. + 17. * 2.))),
            (2, 3, Side::Right)
        ));
        assert!(matches!(
            geometry.cell_at(point(px(5000.), px(5000.))),
            (23, 79, Side::Right)
        ));
        assert!(matches!(
            geometry.cell_at(point(px(0.), px(0.))),
            (0, 0, Side::Left)
        ));
    }
}
