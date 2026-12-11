//! The backend's lifecycle: starting it, restarting it on the same
//! conversation (now or once the turn ends), resuming a saved session and
//! the conversation state a fresh start or switch resets.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::App;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pi_rpc::PiProcess;

use pi_rpc::desktop_rpc::DesktopMethod;

use super::SessionView;
use super::state::desktop::permission::Report;
use super::state::{BackendStatus, Link, Preload, Preloaded, Provisional};
use super::view;
use super::{ReadFailure, ReadOutcome, ReadRequest, ReadSupport};
use crate::shared::language;
use gentle_core::remote_machines::{ServerTrouble, local_agent_error};
use gentle_core::transcript::{NoticeLevel, Transcript};

/// How often a tab waiting for setup looks whether it is done.
const SETUP_POLL: Duration = Duration::from_millis(500);

/// What a `reload_credentials` answer means for the tab.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    /// The registry was rebuilt in place: re-read the models.
    Reloaded,
    /// The backend was replaced before it answered; it read the
    /// credentials when it started.
    Restarted,
    /// Not reloaded: restart the tab, as without the method.
    Restart,
}

fn credentials_settled(outcome: &ReadOutcome) -> Settled {
    match outcome {
        ReadOutcome::CredentialsReloaded(result) if result.reloaded && !result.aborted => {
            Settled::Reloaded
        }
        ReadOutcome::Failed(ReadFailure::Dropped) => Settled::Restarted,
        _ => Settled::Restart,
    }
}

impl SessionView {
    /// Start the backend unless it was started before. Idempotent.
    pub fn ensure_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.started {
            return;
        }
        self.start(window, cx);
        self.animate_banner(cx);
    }

    /// Bloom the rose and write the wordmark in over
    /// [`crate::shared::banner::WRITE`]; the banner paces it.
    fn animate_banner(&mut self, cx: &mut Context<Self>) {
        self.banner_reveal = 0.0;
        self._banner_anim = cx.spawn(async move |this, cx| {
            const FRAME: Duration = Duration::from_millis(16);
            let frames = (crate::shared::banner::WRITE.as_millis() / FRAME.as_millis()) as u32;
            for frame in 1..=frames {
                cx.background_executor().timer(FRAME).await;
                crate::shared::diagnostics::tick();
                let t = frame as f32 / frames as f32;
                if this
                    .update(cx, |this, cx| {
                        this.banner_reveal = t;
                        // Only the hero shows the banner: repaint just this pane, and only then.
                        if this.hero_shown() {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
    }

    /// Without Gentle Shell's `reload_credentials`, new credentials only
    /// reach a backend through a fresh runtime: restart the tab, resuming its
    /// conversation (mid-turn, once the turn ends). A tab not started yet
    /// picks them up when it starts. Packages and the Claude bridge's plan
    /// always need this restart.
    pub fn reload_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A session asleep has no agent to reload: the one its next wake
        // starts reads the settings as they are then.
        if !self.backend.started || self.asleep {
            return;
        }
        if self.transcript.items.is_empty() {
            self.start(window, cx);
        } else {
            let waiting = language::text(cx, "session.lifecycle.reload_models");
            self.restart_when_idle(&waiting, window, cx);
        }
    }

    /// A sign-in was saved (or removed): when this tab's Gentle Shell
    /// advertises `reload_credentials`, it refreshes its model registry in
    /// place (offline, mid-turn too) and the tab keeps running; otherwise,
    /// or if that reload fails, the tab restarts as before.
    pub fn reload_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.started
            && self.read_support(DesktopMethod::ReloadCredentials) == ReadSupport::Rpc
            && let Ok(ticket) = self.read(ReadRequest::ReloadCredentials, cx)
        {
            self.credentials_reload = Some(ticket);
            return;
        }
        self.reload_models(window, cx);
    }

    /// The `reload_credentials` answer, once it arrived: a reloaded
    /// registry re-reads the models it now offers; a failure restarts the
    /// tab. A replaced backend read the credentials when it started.
    pub(super) fn settle_credentials(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.credentials_reload else {
            return;
        };
        let Some(outcome) = self.take_read(ticket) else {
            return;
        };
        self.credentials_reload = None;
        match credentials_settled(&outcome) {
            Settled::Reloaded => self.refresh_models(cx),
            Settled::Restarted => {}
            Settled::Restart => {
                self.in_window(cx, |this, window, cx| this.reload_models(window, cx))
            }
        }
    }

    /// Start again a tab whose backend never came up (gentle-shell missing
    /// or broken, then fixed by onboarding; its folder back). Running and
    /// unstarted tabs are left alone; a backend that exited before any
    /// conversation counts.
    pub fn retry_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let never_ran = match &self.backend.status {
            BackendStatus::Failed(_) | BackendStatus::FolderMissing => true,
            BackendStatus::Exited(_) => {
                self.transcript.items.is_empty()
                    || matches!(self.backend.preload, Preload::Shown(_))
            }
            BackendStatus::Starting | BackendStatus::Ready(_) => false,
        };
        if self.backend.started && never_ran {
            self.start(window, cx);
        }
    }

    /// The "stopped" card's Restart: a backend that exited or could not
    /// start comes back on the tab's conversation. The composer is disabled
    /// while there's no backend, so this is the way back short of closing
    /// the tab.
    pub(super) fn restart_stopped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.backend.status,
            BackendStatus::Exited(_) | BackendStatus::Failed(_)
        ) {
            // A session this machine's server still runs is followed again,
            // on a fresh snapshot: restarting its agent would end its jobs
            // and helpers.
            self.attach_served = crate::features::remote::serves(self.served.as_deref(), cx);
            self.restart_backend(window, cx);
        }
    }

    /// Restart the backend in another folder; the conversation starts fresh.
    pub fn change_cwd(&mut self, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.paths = std::sync::Arc::new(super::view::PathLookup::new(cwd.clone()));
        self.cwd = cwd;
        // A conversation still waiting to be resumed belongs to the old folder.
        self.backend.pending_session = None;
        self.restored_title = None;
        if self.backend.started {
            self.start(window, cx);
        } else {
            self.sync_chrome(cx);
        }
    }

    /// Gentle Shell was updated on disk: run this tab on the new version,
    /// keeping its conversation (the session file is resumed on the new
    /// backend). A tab in the middle of a turn switches when the turn ends.
    pub fn restart_for_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A tab not started yet starts on the new version anyway, and one
        // asleep has no agent to move: its next wake starts the new one.
        if !self.backend.started || self.asleep {
            return;
        }
        let waiting = language::text(cx, "session.lifecycle.updated");
        self.restart_when_idle(&waiting, window, cx);
    }

    /// The backend this tab runs on, its folder and the Gentle Shell version
    /// it started with, while it runs and isn't about to restart anyway.
    pub fn running_shell(&self) -> Option<(gentle_core::backend::Backend, PathBuf, String)> {
        if !self.backend.is_ready() || self.backend.restart_pending {
            return None;
        }
        Some((
            self.runs_on.clone()?,
            self.cwd.clone(),
            self.backend.version.clone()?,
        ))
    }

    /// Gentle Shell was updated outside the app: restart onto the installed
    /// version, as [`Self::restart_for_update`], if this tab still runs
    /// `version` (it may have restarted since it was offered).
    pub fn restart_if_runs(&mut self, version: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .running_shell()
            .is_some_and(|(_, _, running)| running == version)
        {
            self.restart_for_update(window, cx);
        }
    }

    /// `/reload`: a fresh backend on the same conversation (picks up new
    /// extensions and settings); mid-turn it waits for the turn to end.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.transcript.running || !self.extension.dialogs.is_empty() {
            self.backend.restart_pending = true;
            let note = language::text(cx, "session.lifecycle.reload");
            self.note(note, cx);
            return;
        }
        self.in_window(cx, |this, window, cx| this.restart_backend(window, cx));
    }

    /// Switch this session to `mode`. When the backend offers
    /// `set_permission_mode`, the picker's selection is the consent and the
    /// request switches the live session over RPC (`persist: true`); the
    /// confirmed state moves only when the server answers, and a successful
    /// switch never writes the default file or restarts. A Shell without the
    /// method keeps the legacy path below.
    pub(super) fn choose_mode(
        &mut self,
        mode: gentle_core::gentle_state::PermissionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wire_mode = super::to_desktop_mode(mode);
        let applied =
            self.permission
                .set_permission_mode(self.desktop.session(), wire_mode, Some(true));
        match mode_action(applied.report.as_ref()) {
            ModeAction::Legacy if !self.is_remote() => self.legacy_choose_mode(mode, window, cx),
            _ => self.apply_permission(applied, cx),
        }
    }

    /// The legacy mode switch: save `mode` as the default and restart the
    /// backend on the same conversation (mid-turn, once the turn ends). New
    /// sessions start in it too. Used only when Gentle Desktop cannot switch
    /// the live session over RPC.
    fn legacy_choose_mode(
        &mut self,
        mode: gentle_core::gentle_state::PermissionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = pi_rpc::resolve_homes().config;
        if let Err(error) = crate::shared::gentle_state::save_default_mode(&config, mode) {
            let note = language::text(cx, "session.lifecycle.mode_not_saved");
            self.transcript
                .notice(NoticeLevel::Error, format!("{note} {error}"));
            cx.notify();
            return;
        }
        self.default_mode = Some(mode);
        if self.mode == Some(mode) {
            cx.notify();
            return;
        }
        if !self.backend.started {
            // A tab not started yet starts in the saved mode anyway.
        } else if self.transcript.items.is_empty() {
            self.start(window, cx);
        } else {
            let waiting = mode_switch(cx, mode);
            self.restart_when_idle(&waiting, window, cx);
        }
        let mode_now = language::text(cx, "session.lifecycle.mode_now");
        let mode_name = language::text(cx, mode.label_key());
        window.push_notification(Notification::info(format!("{mode_now} {mode_name}")), cx);
        cx.notify();
    }

    /// A server that advertised `set_permission_mode` answered
    /// `unsupported_method`. Keep the legacy save+restart behavior once, but
    /// defer the restart through `restart_pending` so the batch that delivered
    /// the response finishes against the backend being replaced.
    pub(super) fn legacy_choose_mode_deferred(
        &mut self,
        mode: gentle_core::gentle_state::PermissionMode,
        cx: &mut Context<Self>,
    ) {
        let config = pi_rpc::resolve_homes().config;
        if let Err(error) = crate::shared::gentle_state::save_default_mode(&config, mode) {
            let note = language::text(cx, "session.lifecycle.mode_not_saved");
            self.transcript
                .notice(NoticeLevel::Error, format!("{note} {error}"));
            cx.notify();
            return;
        }
        self.default_mode = Some(mode);
        if self.mode == Some(mode) || !self.backend.started {
            cx.notify();
            return;
        }
        self.backend.restart_pending = true;
        let waiting = mode_switch(cx, mode);
        self.transcript.notice(NoticeLevel::Info, waiting);
        cx.notify();
    }

    /// Restart the backend on the same conversation now, or, mid-turn or with
    /// a dialog open, once that settles (`waiting` tells the user).
    fn restart_when_idle(&mut self, waiting: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.transcript.running || !self.extension.dialogs.is_empty() {
            self.backend.restart_pending = true;
            self.transcript.notice(NoticeLevel::Info, waiting.into());
            cx.notify();
        } else {
            self.restart_backend(window, cx);
        }
    }

    pub(super) fn restart_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.restart_pending = false;
        if let Some(path) = self.session_file() {
            self.backend.pending_session = Some(path);
        }
        self.start(window, cx);
    }

    /// Ask the backend to stop, without waiting for it; whether one was
    /// running. The app quits with this, before any tab is released.
    pub fn shutdown_backend(&self) -> bool {
        let BackendStatus::Ready(link) = &self.backend.status else {
            return false;
        };
        link.shutdown(Duration::from_secs(3));
        true
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_none() && crate::features::onboarding::setup_running(cx) {
            self.start_after_setup(window, cx);
            return;
        }
        // The start that follows attaches to its server's session, or asks
        // its server to restart it, and either wakes a session asleep: the
        // tab is awake from here on, and its server lists it so right after.
        self.asleep = false;
        self.waking = None;
        self.backend.after_setup = false;
        self._after_setup = Task::ready(());
        self.shutdown_backend();
        self.backend.started = true;
        self.backend.status = BackendStatus::Starting;
        #[cfg(test)]
        if let Some(inert) = cx.try_global::<super::InertTestBackend>() {
            inert.0.set(inert.0.get() + 1);
            return;
        }
        // Asked again of the new backend: until it answers, the tab runs no
        // known version.
        self.backend.version = None;
        self.backend.startup = crate::features::diagnostics::StartupClock::start();
        self.models.loaded = false;
        // This tab now has a backend of its own to ask: the previous one's
        // Desktop answers and event numbering are gone.
        self.desktop.reset();
        self.permission.reset(self.desktop.session());
        self.transcript = Transcript::default();
        self.markdown.clear();
        self.expanded.clear();
        self.live = view::Live::default();
        self.extension.dialogs.clear();
        self.extension.statuses.clear();
        self.extension.widgets.clear();
        self.activity.agents = None;
        self.activity.jobs.clear();
        self.activity.job_commands.clear();
        self.activity.phase = None;
        self.todo.apply(Vec::new());
        self.session_name = None;
        self.title = None;
        self.capture = None;
        self.usage.compacting = false;
        self.usage.reset_context();
        self.fork_pending = false;
        self.set_model_default(None, cx);
        if self.remote.is_some() {
            self.follow_remote(window, cx);
            return;
        }
        // A folder that's gone starts nothing: spawning there would blame
        // the launcher. The tab says so and keeps the conversation it would
        // resume for when the folder is back, never resuming it elsewhere.
        if !self.cwd.is_dir() {
            self.backend.status = BackendStatus::FolderMissing;
            self.models.provisional = Provisional::Off;
            self._provisional = Task::ready(());
            // The replaced backend's events (its exit) no longer reach the tab.
            self._io = Task::ready(());
            self.sync_chrome(cx);
            cx.notify();
            return;
        }
        self.refresh_git(cx);
        self.read_provisional_model(cx);
        let cwd = self.cwd.clone();
        // A conversation to open goes in at launch (`--session`), not by
        // `switch_session` after: Gentle Shell treats the launch session as
        // fresh, so it starts in the saved permission mode, while a switched
        // one starts in Normal.
        let resume = self.backend.pending_session.take();
        let launched = resume.clone();
        match &resume {
            Some(path) => self.preload_session(path.clone(), cx),
            None => {
                self.backend.preload = Preload::Off;
                self._preload = Task::ready(());
            }
        }
        // Agent UI: the extension loads in the app's mode (a change made
        // while it starts is sent once it is ready).
        let genui_mode = crate::features::genui::mode::mode(cx);
        // Where agents' pages go, as chosen now: a change applies to the tabs
        // started (or restarted) after it.
        let env: Vec<(String, String)> = [crate::features::genui::mode::launch_env(genui_mode)]
            .into_iter()
            .chain(gentle_core::web_browsers::design_launch_env(
                crate::features::browser::external::agent_pages(cx),
                crate::platform::display::window()
                    == gentle_core::display_server::DisplayServer::Wayland,
            ))
            .collect();
        let canvas = self.canvas.clone();
        // The backend chosen when the tab first started: a restart resumes
        // its conversation there, wherever new tabs go now.
        let runs_on = self.runs_on.clone();
        let served = self.served.clone();
        let attach = std::mem::take(&mut self.attach_served);
        let title = cwd
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| cwd.display().to_string());
        let folder = cwd.to_string_lossy().into_owned();
        self._io = cx.spawn_in(window, async move |this, cx| {
            let (runs_on, cwd) = match runs_on {
                Some(runs_on) => (runs_on, cwd),
                None => {
                    cx.background_executor()
                        .spawn(async move { (crate::features::backend::for_tab(&cwd), cwd) })
                        .await
                }
            };
            // This computer's agents run in its server, so they outlive the
            // app, and never in the app: a tab whose server is down says
            // why, and its Try again asks the server again. A WSL distro or
            // a container runs its agent from the app, as before.
            let here = matches!(runs_on, gentle_core::backend::Backend::Local);
            if here && let Err(why) = this_machine_up(&this, cx).await {
                let _ = this.update(cx, |this, cx| {
                    this.backend.status = BackendStatus::Failed(why);
                    cx.notify();
                });
                return;
            }
            let built = cx
                .background_executor()
                .spawn(async move {
                    // The canvas this agent works on: its extension's tools.
                    let files: Vec<(String, &std::path::Path)> = canvas
                        .as_deref()
                        .map(|file| (crate::features::canvas::AGENT_ENV.to_string(), file))
                        .into_iter()
                        .collect();
                    let spec = crate::features::backend::launch_spec(&runs_on, &cwd, &env, &files)?;
                    let resolved = std::time::Instant::now();
                    // A conversation listed from this computer's view of the
                    // backend's home reads there as the backend's path.
                    let resume = resume.map(|path| {
                        let path = path.to_string_lossy();
                        runs_on.path(&path).unwrap_or_else(|| path.into_owned())
                    });
                    // What this machine's server adds to its own launch for
                    // the tab.
                    let launch = here.then(|| served_launch(&env, &files));
                    anyhow::Ok((spec, runs_on, resume, resolved, launch))
                })
                .await;
            let (mut spec, runs_on, resume, resolved, launch) = match built {
                Ok(built) => built,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.backend.status = BackendStatus::Failed(format!("{error:#}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let started = match launch {
                Some(launch) => {
                    let asked = this.update(cx, |_, cx| {
                        crate::features::remote::start_here(
                            served.as_deref(),
                            attach,
                            &folder,
                            &launch,
                            resume.as_deref(),
                            cx,
                        )
                    });
                    let started = match asked {
                        Err(_) => return,
                        Ok(Err(why)) => Err(local_agent_error(ServerTrouble::Down(&why))),
                        Ok(Ok(answer)) => match answer.recv().await {
                            Ok(started) => started
                                .map_err(|why| local_agent_error(ServerTrouble::Refused(&why))),
                            Err(_) => Err(local_agent_error(ServerTrouble::Down(
                                "its connection closed",
                            ))),
                        },
                    };
                    let id = match started {
                        Ok(id) => id,
                        Err(why) => {
                            let _ = this.update(cx, |this, cx| {
                                this.backend.status = BackendStatus::Failed(why);
                                cx.notify();
                            });
                            return;
                        }
                    };
                    let followed = this.update(cx, |this, cx| {
                        this.served = Some(id.clone());
                        crate::features::remote::follow(
                            &crate::features::remote::SessionRef {
                                machine: gentle_core::remote_machines::THIS_MACHINE.into(),
                                machine_name: "This machine".into(),
                                session: id,
                                title,
                            },
                            cx,
                        )
                    });
                    match followed {
                        Err(_) => return,
                        Ok(followed) => followed
                            .map(|(session, rx)| (Link::Remote(session), rx))
                            .map_err(anyhow::Error::msg),
                    }
                }
                None => {
                    if let Some(path) = &resume {
                        spec.args.push("--session".into());
                        spec.args.push(path.clone());
                    }
                    let spec = spec.clone();
                    cx.background_executor()
                        .spawn(async move { PiProcess::spawn(&spec) })
                        .await
                        .map(|(process, rx)| (Link::Local(process), rx))
                }
            };
            let (link, rx) = match started {
                Ok(started) => started,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.backend.status = BackendStatus::Failed(format!("{error:#}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let spawned_at = std::time::Instant::now();
            // The version is only shown: asked while the backend boots, not
            // before (`--version` is a cold Node start).
            let probe = {
                let runs_on = runs_on.clone();
                cx.background_executor()
                    .spawn(async move { crate::features::backend::shell_version(&runs_on, &spec) })
            };
            let ok = this.update(cx, |this, cx| {
                this.backend.status = BackendStatus::Ready(link);
                this.backend.startup.spawned(resolved, spawned_at);
                this.runs_on = Some(runs_on);
                this.genui_mode = genui_mode;
                this.sync_genui_mode(cx);
                if let Some(path) = launched {
                    this.session_file = Some(path);
                }
                this.refresh_state(cx);
                // Kept until the switch lands, so the window saves this
                // path rather than the blank session it replaces.
                if let Some(path) = this.backend.pending_session.clone() {
                    this.open_session(path, cx);
                }
                if let Some(prompt) = this.backend.pending_prompt.take() {
                    this.run_text(prompt, cx);
                }
                cx.notify();
            });
            if ok.is_err() {
                return;
            }
            // Owned by this task: a tab closed or restarted first never
            // gets the old backend's version.
            let version = {
                let (this, mut cx) = (this.clone(), cx.clone());
                async move {
                    let version = probe.await;
                    let _ = this.update(&mut cx, |this, cx| {
                        this.backend.version = version;
                        cx.notify();
                    });
                }
            };
            smol::future::zip(version, apply_incoming(&this, &rx, cx)).await;
        });
        self.sync_chrome(cx);
        cx.notify();
    }

    /// Follow the other machine's session instead of starting a backend:
    /// its snapshot comes once its machine is connected.
    fn follow_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.remote.clone() else {
            return;
        };
        self.reconnecting = false;
        self._io = Task::ready(());
        match crate::features::remote::follow(&at, cx) {
            Ok((session, rx)) => {
                self.backend.status = BackendStatus::Ready(Link::Remote(session));
                self._io = cx.spawn_in(window, async move |this, cx| {
                    apply_incoming(&this, &rx, cx).await;
                });
            }
            Err(error) => self.backend.status = BackendStatus::Failed(error),
        }
        self.sync_chrome(cx);
        cx.notify();
    }

    /// Show the agent home's default model (`settings.json`) in the model
    /// picker while the backend starts, marked provisional, instead of "No
    /// model": read off the UI thread, it shows unless `get_state` answered
    /// first, and that answer replaces it. A tab that already shows a model
    /// (a restart) keeps it until `get_state` answers, as before. Only a home
    /// this computer reads for the tab's backend counts (`backend::
    /// agent_settings`); display only, never sent to the agent.
    fn read_provisional_model(&mut self, cx: &mut Context<Self>) {
        if self.models.current.is_some() {
            self.models.provisional = Provisional::Off;
            self._provisional = Task::ready(());
            return;
        }
        self.models.provisional = Provisional::Reading;
        let runs_on = self.runs_on.clone();
        let cwd = self.cwd.clone();
        self._provisional = cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let runs_on =
                        runs_on.unwrap_or_else(|| crate::features::backend::for_tab(&cwd));
                    let text = crate::features::backend::agent_settings(&runs_on)?;
                    let settings = serde_json::from_str(&text).ok()?;
                    gentle_core::agent_settings::default_model(&settings)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.models.provisional.read(found);
                cx.notify();
            });
        });
    }

    /// Show the conversation `path` resumes to while the backend starts:
    /// the session file is read off the UI thread and goes through the same
    /// `load_messages` as the backend's `get_messages` answer, which then
    /// replaces it. A start begun meanwhile drops the read (the task goes);
    /// a missing, unreadable or oversized file leaves the tab as it was. A
    /// backend reached through a command reads its session files on its
    /// side (`backend::read` goes through `cat` there), so its tabs wait
    /// for it as before rather than read a path this computer may not hold.
    pub(super) fn preload_session(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.backend.preload = Preload::Reading;
        let runs_on = self.runs_on.clone();
        let cwd = self.cwd.clone();
        self._preload = cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move {
                let runs_on = runs_on.unwrap_or_else(|| crate::features::backend::for_tab(&cwd));
                if matches!(runs_on, gentle_core::backend::Backend::Command { .. }) {
                    return None;
                }
                crate::features::sessions::resumed_messages(&path)
            });
            let Some(messages) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.show_preloaded(messages, cx));
        });
    }

    /// The file's conversation, read: shown unless the backend answered
    /// `get_messages` first, or the tab already shows something (a notice)
    /// that loading it would wipe.
    pub(super) fn show_preloaded(
        &mut self,
        messages: Vec<serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        if self.backend.preload != Preload::Reading
            || !self.transcript.items.is_empty()
            || messages.is_empty()
        {
            return;
        }
        let history = self.prompt_history.clone();
        let todo = self.todo.tasks.clone();
        self.apply_messages(&messages);
        self.backend.preload = Preload::Shown(Preloaded {
            messages,
            history,
            todo,
        });
        self.backend.startup.file_shown();
        cx.notify();
    }

    /// Setup is installing: start once it is done. Gentle Shell's launcher
    /// sets up a home that isn't set up yet by itself when an agent starts,
    /// running the installs `gentle-shell setup` is running into the same
    /// npm folder, and two at once fail (`ENOTEMPTY`). A running backend
    /// keeps running until then.
    fn start_after_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.started = true;
        self.backend.after_setup = true;
        if !self.backend.is_ready() {
            self.backend.status = BackendStatus::Starting;
        }
        self._after_setup = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(SETUP_POLL).await;
                match this.update(cx, |_, cx| crate::features::onboarding::setup_running(cx)) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => return,
                }
            }
            let _ = this.update_in(cx, |this, window, cx| this.start(window, cx));
        });
        self.sync_chrome(cx);
        cx.notify();
    }

    /// Switch to `path` as soon as the backend is ready.
    pub fn resume_when_ready(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.link().is_some() {
            self.open_session(path, cx);
        } else {
            self.backend.pending_session = Some(path);
        }
    }

    /// Forget the conversation shown, for another one on the same backend.
    pub(super) fn reset_conversation(&mut self) {
        self.transcript = Transcript::default();
        self.backend.preload = Preload::Off;
        self.markdown.clear();
        self.expanded.clear();
        self.todo.apply(Vec::new());
        self.activity.jobs.clear();
        self.activity.phase = None;
        self.session_name = None;
        self.restored_title = None;
        self.activity.agents = None;
        self.live = view::Live::default();
        self.capture = None;
        self.usage.reset_session_stats();
        self.usage.context_latch.rearm();
    }
}

impl SessionView {
    /// Run `spec` as this tab's backend, its records applied as `start`
    /// applies a resolved one's: for tests with a stand-in backend.
    #[cfg(all(test, unix))]
    pub(crate) fn start_stand_in(
        &mut self,
        spec: &pi_rpc::LaunchSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (process, rx) = PiProcess::spawn(spec).expect("the stand-in backend starts");
        // Never the real one when it is first drawn.
        self.backend.started = true;
        self.backend.status = BackendStatus::Ready(Link::Local(process));
        self._io = cx.spawn_in(window, async move |this, cx| {
            apply_incoming(&this, &rx, cx).await;
        });
    }
}

/// Wait while this machine's server is still being reached (the app just
/// started; the bridge starts the server when none runs), within
/// [`THIS_MACHINE_WAIT`]: up, or what the tab says instead.
async fn this_machine_up(
    this: &WeakEntity<SessionView>,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    use crate::features::remote::MachineState;
    let deadline = std::time::Instant::now() + THIS_MACHINE_WAIT;
    loop {
        let state = this
            .update(cx, |_, cx| crate::features::remote::this_machine(cx))
            .ok()
            .flatten();
        let why = match state {
            Some(MachineState::Connected) => return Ok(()),
            Some(MachineState::Connecting) if std::time::Instant::now() < deadline => {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                continue;
            }
            Some(MachineState::Connecting) => ServerTrouble::NoAnswer {
                secs: THIS_MACHINE_WAIT.as_secs(),
            },
            Some(MachineState::Unreachable(why) | MachineState::Refused(why)) => {
                return Err(local_agent_error(ServerTrouble::Down(&why)));
            }
            None => ServerTrouble::Down("this machine's server isn't connected"),
        };
        return Err(local_agent_error(why));
    }
}

/// How long a tab waits for this machine's server before it says the
/// server didn't answer.
const THIS_MACHINE_WAIT: Duration = Duration::from_secs(15);

/// What this machine's server adds to its own launch for a local tab: the
/// tab's variables (`env`, and its canvas in `files`), the app's instance
/// record (as `features::backend::launch_spec` gives a local agent), and the
/// app's toolchain, instructions and extensions.
fn served_launch(
    env: &[(String, String)],
    files: &[(String, &std::path::Path)],
) -> pi_rpc::remote::relay::Launch {
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let mut variables = env.to_vec();
    variables.extend(files.iter().map(|(key, file)| (key.clone(), text(file))));
    if let Some(record) = crate::platform::instance::record_path() {
        variables.push((crate::platform::instance::AGENT_ENV.into(), text(&record)));
    }
    let options = pi_rpc::LaunchOptions::current();
    pi_rpc::remote::relay::Launch {
        env: variables,
        system_prompt: options.system_prompt.as_deref().map(text),
        extensions: options.extensions.iter().map(|file| text(file)).collect(),
        path: options.extra_path.iter().map(|dir| text(dir)).collect(),
    }
}

/// Apply what the backend sends to the tab `this`, in order, until it stops
/// or the tab is gone. Each batch is applied at once; its repaint comes at
/// the stream's pace ([`crate::shared::ui::repaint_stream`]).
async fn apply_incoming(
    this: &WeakEntity<SessionView>,
    rx: &async_channel::Receiver<pi_rpc::Incoming>,
    cx: &mut AsyncWindowContext,
) {
    while let Ok(first) = rx.recv().await {
        // One update for what is already queued, as much as
        // `UPDATE_BUDGET` allows.
        let deadline = Instant::now() + UPDATE_BUDGET;
        if this
            .update_in(cx, |this, window, cx| {
                this.stream_batch(queued_until(first, rx, deadline), window, cx)
            })
            .is_err()
        {
            break;
        }
        if !rx.is_empty() {
            // A burst: let the loop handle input and draw before the rest
            // (`recv` would return at once without it).
            smol::future::yield_now().await;
        }
    }
}

/// How long one update goes on applying queued `Incoming` items. A burst
/// beyond it goes on in later updates, in order, after the event loop has
/// drawn; nothing is dropped.
const UPDATE_BUDGET: Duration = Duration::from_millis(4);

/// `first` plus what is queued behind it, in arrival order, until
/// `deadline`: each item is taken as the one before it was applied, so the
/// budget counts applying them. Whatever is not taken stays queued.
fn queued_until<T>(
    first: T,
    rx: &async_channel::Receiver<T>,
    deadline: Instant,
) -> impl Iterator<Item = T> + '_ {
    std::iter::once(first).chain(std::iter::from_fn(move || {
        if Instant::now() >= deadline {
            return None;
        }
        rx.try_recv().ok()
    }))
}

/// What one picker selection should do, from the permission slice's answer to
/// `set_permission_mode`.
enum ModeAction {
    /// Send the RPC request and wait for the server's truth: never write the
    /// default file or restart for this.
    Request,
    /// The peer does not offer the live switch: keep the legacy save+restart
    /// path once.
    Legacy,
    /// A failure (or a second in-flight selection): report, never fall back.
    Report,
}

fn mode_action(report: Option<&Report>) -> ModeAction {
    match report {
        None => ModeAction::Request,
        Some(Report::Unsupported) | Some(Report::UnsupportedMethod) => ModeAction::Legacy,
        Some(_) => ModeAction::Report,
    }
}

/// The notice a tab that switches permission mode once the turn ends shows:
/// "Permissions switch to X when the current turn ends."
fn mode_switch(cx: &App, mode: gentle_core::gentle_state::PermissionMode) -> String {
    format!(
        "{} {} {}",
        language::text(cx, "session.lifecycle.mode_switch.prefix"),
        language::text(cx, mode.label_key()),
        language::text(cx, "session.lifecycle.mode_switch.suffix")
    )
}

#[cfg(test)]
mod tests {
    use pi_rpc::desktop_rpc::{AuthStatus, DesktopErrorInfo, DesktopRpcError, ReloadCredentials};

    use std::time::{Duration, Instant};

    use super::{ModeAction, mode_action, queued_until};
    use super::{ReadFailure, ReadOutcome, Report, Settled, credentials_settled};

    fn reloaded(reloaded: bool, aborted: bool) -> ReadOutcome {
        ReadOutcome::CredentialsReloaded(ReloadCredentials {
            reloaded,
            aborted,
            failed_providers: Vec::new(),
            status: AuthStatus {
                providers: Vec::new(),
                truncated: false,
            },
        })
    }

    /// Only a registry Gentle Shell rebuilt keeps the tab running; anything
    /// else restarts it as before, except a backend already replaced.
    #[test]
    fn only_a_reloaded_registry_spares_the_restart() {
        assert_eq!(
            credentials_settled(&reloaded(true, false)),
            Settled::Reloaded
        );
        assert_eq!(credentials_settled(&reloaded(true, true)), Settled::Restart);
        assert_eq!(
            credentials_settled(&reloaded(false, false)),
            Settled::Restart
        );
        assert_eq!(
            credentials_settled(&ReadOutcome::Failed(ReadFailure::Timeout)),
            Settled::Restart
        );
        assert_eq!(
            credentials_settled(&ReadOutcome::Failed(ReadFailure::Dropped)),
            Settled::Restarted
        );
    }

    #[test]
    fn an_update_takes_what_is_queued_in_order_while_its_budget_lasts() {
        let taken = |first, rx: &async_channel::Receiver<i32>, deadline| {
            queued_until(first, rx, deadline).collect::<Vec<_>>()
        };
        let later = Instant::now() + Duration::from_secs(60);
        let (tx, rx) = async_channel::unbounded();
        for n in 1..=4 {
            tx.try_send(n).unwrap();
        }
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![1, 2, 3, 4]);
        assert!(rx.is_empty());

        // A burst well past the old 128-item update: all of it, in order.
        for n in 0..1000 {
            tx.try_send(n).unwrap();
        }
        assert_eq!(
            taken(rx.try_recv().unwrap(), &rx, later),
            (0..1000).collect::<Vec<_>>()
        );

        // Budget spent: only the item that woke the update; the rest stays
        // queued, in order, for the next one. Nothing is dropped.
        for n in 5..=7 {
            tx.try_send(n).unwrap();
        }
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, Instant::now()), vec![5]);
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![6, 7]);

        // An update that stops partway (a restart) leaves the rest queued.
        for n in 8..=11 {
            tx.try_send(n).unwrap();
        }
        let mut update = queued_until(rx.try_recv().unwrap(), &rx, later);
        assert_eq!((update.next(), update.next()), (Some(8), Some(9)));
        drop(update);
        assert_eq!(rx.len(), 2);
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![10, 11]);

        // A closed channel still yields what was queued before closing.
        tx.try_send(13).unwrap();
        tx.try_send(14).unwrap();
        drop(tx);
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![13, 14]);
    }

    #[test]
    fn a_picker_selection_requests_legacy_or_reports() {
        // No report: the RPC request goes out; never a file write or restart.
        assert!(matches!(mode_action(None), ModeAction::Request));
        // Missing capability or a server `unsupported_method` keeps the legacy
        // save+restart path once.
        assert!(matches!(
            mode_action(Some(&Report::Unsupported)),
            ModeAction::Legacy
        ));
        assert!(matches!(
            mode_action(Some(&Report::UnsupportedMethod)),
            ModeAction::Legacy
        ));
        // Every other failure is reported, never silently fallen back to.
        let failure = Report::Failure(DesktopRpcError::RequestInFlight {
            request_id: "desktop-1".into(),
        });
        assert!(matches!(mode_action(Some(&failure)), ModeAction::Report));
        let persist = Report::PersistError(DesktopErrorInfo {
            code: "readonly".into(),
            message: "nope".into(),
        });
        assert!(matches!(mode_action(Some(&persist)), ModeAction::Report));
        // Capabilities still loading, and a timeout, must report instead of
        // writing the default file or restarting through the legacy path.
        assert!(matches!(
            mode_action(Some(&Report::NotReady)),
            ModeAction::Report
        ));
        assert!(matches!(
            mode_action(Some(&Report::Timeout)),
            ModeAction::Report
        ));
    }

    /// A headless tab whose backend is `program`, reached as a command
    /// backend (its prefix), so the launch never looks for this computer's
    /// `gentle-shell`. Not started yet: marked started, so drawing it
    /// doesn't start it either.
    #[cfg(unix)]
    fn tab_on<'a>(
        program: &std::path::Path,
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        gpui_kit::Entity<super::SessionView>,
        &'a mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let cwd = program.parent().unwrap().to_path_buf();
        let prefix = vec![program.to_string_lossy().into_owned()];
        cx.add_window_view(|window, cx| {
            let mut view = super::SessionView::new(cwd, None, window, cx, false);
            view.runs_on = Some(gentle_core::backend::Backend::Command { prefix });
            view.backend.started = true;
            view
        })
    }

    /// A fresh, empty temp dir for one test: the fake launcher appends to
    /// its log, so a leftover from an earlier run with this pid goes first.
    #[cfg(unix)]
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gs-lifecycle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A fake `gentle-shell` in `dir`, logging to `dir/log`. RPC mode starts
    /// at once and notes the tab's first command. `--version` answers
    /// `version` only once `dir/release` exists, and gives up after about
    /// 10 s, so a failed test leaves no probe behind. Anything else (the
    /// login PATH probe) fails.
    #[cfg(unix)]
    fn fake_launcher(dir: &std::path::Path, version: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let program = dir.join("gentle-shell");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\ndir='{}'\ncase \" $* \" in\n\
                 *' --version ')\n\
                 i=0\n\
                 while [ ! -e \"$dir/release\" ]; do\n\
                 i=$((i + 1)); [ \"$i\" -gt 200 ] && exit 1\n\
                 sleep 0.05\n\
                 done\n\
                 echo version >> \"$dir/log\"; echo 'gentle-shell {version}' ;;\n\
                 *' --mode rpc ')\n\
                 echo rpc >> \"$dir/log\"; read -r line; echo talked >> \"$dir/log\"\n\
                 exec cat > /dev/null ;;\n\
                 *) exit 1 ;;\n\
                 esac\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// The lines of `dir/log` so far.
    #[cfg(unix)]
    fn log(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Whether `done` holds within 10 s: real processes and their reader
    /// threads run on their own time. Only a bound, never a pass condition.
    #[cfg(unix)]
    fn within(mut done: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done() {
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        true
    }

    /// Stop the tab's backend and wait until it is gone.
    #[cfg(unix)]
    fn stop(view: &gpui_kit::Entity<super::SessionView>, cx: &mut gpui::VisualTestContext) {
        use super::BackendStatus;

        view.read_with(cx, |view, _| assert!(view.shutdown_backend()));
        let exited = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                matches!(view.backend.status, BackendStatus::Exited(_))
            })
        });
        assert!(exited, "the backend did not exit");
    }

    /// The backend starts, and the tab talks to it, while `--version` (a
    /// cold Node start) is still held; its answer still shows once released.
    #[cfg(unix)]
    #[gpui::test]
    fn the_tab_talks_to_its_backend_before_the_version_probe_ends(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("version");
        let program = fake_launcher(&dir, "9.9.9");

        // A real process: its reader threads wake the tab.
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        // The probe is released only once the tab has talked to its backend
        // (or, failing that, at the deadline, so nothing hangs).
        let release = std::thread::spawn({
            let dir = dir.clone();
            move || {
                let talked = within(|| log(&dir).iter().any(|line| line == "talked"));
                let held = !log(&dir).iter().any(|line| line == "version");
                std::fs::write(dir.join("release"), "").unwrap();
                (talked, held)
            }
        });
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        // Runs the probe too, which waits for the release.
        cx.run_until_parked();

        let (talked, held) = release.join().unwrap();
        assert!(
            talked,
            "the tab never talked to its backend while --version was held"
        );
        assert!(held);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::Ready(_)));
            assert_eq!(view.backend.version.as_deref(), Some("9.9.9"));
            // The diagnostics see the spawn; the fake backend never wrote
            // or answered.
            let startup = view.resources().startup.expect("no startup steps");
            let (resolved, spawned) = (startup.resolved_ms.unwrap(), startup.spawned_ms.unwrap());
            assert!(resolved <= spawned);
            assert_eq!(
                (
                    startup.first_record_ms,
                    startup.state_ms,
                    startup.messages_ms
                ),
                (None, None, None)
            );
        });
        assert_eq!(log(&dir), ["rpc", "talked", "version"]);

        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab restarted onto another backend while the first one's version
    /// is on its way never shows that version: the answer belongs to the
    /// task the restart replaced.
    #[cfg(unix)]
    #[gpui::test]
    fn a_restart_drops_the_old_backends_version(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let first_dir = temp_dir("restart-a");
        let second_dir = temp_dir("restart-b");
        let first = fake_launcher(&first_dir, "1.1.1");
        let second = fake_launcher(&second_dir, "2.2.2");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&first, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        // The test scheduler runs a probe on this thread, in one step: step
        // until the first backend's `--version` has answered, before the tab
        // applies it.
        std::fs::write(first_dir.join("release"), "").unwrap();
        let answered = within(|| {
            cx.executor().tick();
            log(&first_dir).iter().any(|line| line == "version")
        });
        assert!(answered, "the first backend's --version never answered");
        let first_pid = view.read_with(cx, |view, _| {
            assert_eq!(view.backend.version, None);
            let BackendStatus::Ready(super::Link::Local(process)) = &view.backend.status else {
                panic!("the first backend is not running");
            };
            process.pid()
        });

        // `/reload`'s restart, onto the second launcher.
        view.update_in(cx, |view, window, cx| {
            view.runs_on = Some(gentle_core::backend::Backend::Command {
                prefix: vec![second.to_string_lossy().into_owned()],
            });
            view.restart_backend(window, cx);
        });
        std::fs::write(second_dir.join("release"), "").unwrap();
        let mut shown = Vec::new();
        let settled = within(|| {
            cx.executor().tick();
            let version = view.read_with(cx, |view, _| view.backend.version.clone());
            if !shown.contains(&version) {
                shown.push(version.clone());
            }
            version.as_deref() == Some("2.2.2")
        });
        assert!(settled, "the second backend's version never showed");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.backend.version.as_deref(), Some("2.2.2"));
        });
        assert_eq!(shown, [None, Some("2.2.2".to_string())]);

        // The first backend is gone too, not just replaced.
        let gone = within(|| {
            !std::process::Command::new("kill")
                .args(["-0", &first_pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        });
        assert!(gone, "the first backend is still running");
        stop(&view, cx);
        std::fs::remove_dir_all(&first_dir).unwrap();
        std::fs::remove_dir_all(&second_dir).unwrap();
    }

    /// An outside update's restart offer acts only on a tab still running
    /// the version it was offered for, and a restarted tab runs no known
    /// version until its new backend answers, so a second click restarts
    /// nothing.
    #[cfg(unix)]
    #[gpui::test]
    fn an_update_offer_restarts_only_tabs_still_on_its_version(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("outside-update");
        let program = fake_launcher(&dir, "1.1.1");
        std::fs::write(dir.join("release"), "").unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        let pid = |view: &super::SessionView| match &view.backend.status {
            BackendStatus::Ready(super::Link::Local(process)) => Some(process.pid()),
            _ => None,
        };
        let known = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.running_shell().is_some())
        });
        assert!(known, "the tab never learned its version");
        let first = view.read_with(cx, |view, _| pid(view)).unwrap();

        view.update_in(cx, |view, window, cx| {
            view.restart_if_runs("0.0.9", window, cx)
        });
        view.read_with(cx, |view, _| assert_eq!(pid(view), Some(first)));

        view.update_in(cx, |view, window, cx| {
            view.restart_if_runs("1.1.1", window, cx);
            assert_eq!(view.running_shell(), None);
            view.restart_if_runs("1.1.1", window, cx);
        });
        let restarted = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                pid(view).is_some_and(|pid| pid != first) && view.running_shell().is_some()
            })
        });
        assert!(restarted, "the tab did not restart onto a new backend");
        let starts = || log(&dir).iter().filter(|line| *line == "rpc").count();
        assert!(within(|| starts() >= 2), "the new backend never started");
        cx.run_until_parked();
        assert_eq!(starts(), 2, "one offer restarted the tab more than once");
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A backend that can't start still fails the tab with the same message.
    #[cfg(unix)]
    #[gpui::test]
    fn a_backend_that_cannot_start_fails_the_tab(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("missing");
        let program = dir.join("gentle-shell");
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        cx.run_until_parked();

        view.read_with(cx, |view, _| {
            let BackendStatus::Failed(error) = &view.backend.status else {
                panic!("the tab did not fail");
            };
            assert_eq!(
                *error,
                format!(
                    "failed to start {}: No such file or directory (os error 2)",
                    program.display()
                )
            );
            assert_eq!(view.backend.version, None);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While setup installs, a tab starts no backend: Gentle Shell's
    /// launcher would set its home up by itself, the same installs into the
    /// same npm folder at once. Retried after an install meanwhile, the tab
    /// waits, and starts once, by itself, when setup is done.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_waits_for_setup_to_start_its_backend(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("setup");
        let program = fake_launcher(&dir, "9.9.9");
        std::fs::write(dir.join("release"), "").unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        // gentle-shell was missing when the tab first started.
        view.update(cx, |view, _| {
            view.backend.status = BackendStatus::Failed("not installed".into());
        });
        let setup = cx.update(|_, cx| crate::features::onboarding::hold_setup(cx));

        // Retried after the Gentle Shell step, then asked to start again.
        view.update_in(cx, |view, window, cx| {
            view.retry_start(window, cx);
            view.start(window, cx);
        });
        cx.executor().advance_clock(super::SETUP_POLL * 3);
        cx.run_until_parked();
        assert_eq!(log(&dir), Vec::<String>::new(), "started during setup");
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::Starting));
            assert!(view.backend.after_setup);
        });

        drop(setup);
        cx.executor().advance_clock(super::SETUP_POLL);
        let started = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        });
        assert!(started, "the tab never started once setup was done");
        // Ready means spawned; the launcher notes its start on its own time.
        let starts = || log(&dir).iter().filter(|line| *line == "rpc").count();
        assert!(within(|| starts() >= 1), "the backend never started");
        let pid = |view: &super::SessionView| match &view.backend.status {
            BackendStatus::Ready(super::Link::Local(process)) => Some(process.pid()),
            _ => None,
        };
        let first = view
            .read_with(cx, |view, _| pid(view))
            .expect("no backend process");
        cx.executor().advance_clock(super::SETUP_POLL * 3);
        cx.run_until_parked();
        // A second start would replace the process, logged or not yet.
        view.read_with(cx, |view, _| assert_eq!(pid(view), Some(first)));
        assert_eq!(starts(), 1, "one backend, started once");

        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab whose folder is gone starts nothing (no launcher blamed) and
    /// keeps the conversation it would resume; moved to a folder that
    /// exists, it starts there on a new conversation.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_folder_is_gone_starts_nothing_and_keeps_its_conversation(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;

        let dir = temp_dir("gone");
        let program = fake_launcher(&dir, "1.0.0");
        std::fs::write(dir.join("release"), "").unwrap();
        let gone = dir.join("shop.worktrees").join("restore-me");
        let conversation = std::path::PathBuf::from("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.cwd = gone.clone();
            view.backend.pending_session = Some(conversation.clone());
            view.start(window, cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::FolderMissing));
            assert_eq!(view.cwd(), &gone);
            assert_eq!(view.session_file(), Some(conversation.clone()));
        });
        assert!(
            log(&dir).is_empty(),
            "a backend started in a folder that's gone"
        );

        view.update_in(cx, |view, window, cx| {
            view.change_cwd(dir.clone(), window, cx)
        });
        let talked = within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line == "talked")
        });
        assert!(talked, "the tab did not start in the folder it moved to");
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::Ready(_)));
            assert_eq!(view.session_file(), None);
        });
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A fake `gentle-shell` in `dir` that logs each RPC launch with its
    /// arguments, then stays up until its input closes.
    #[cfg(unix)]
    fn args_launcher(dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let program = dir.join("gentle-shell");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\ncase \" $* \" in\n\
                 *' --mode rpc '*) echo \"rpc $*\" >> '{}/log'; exec cat > /dev/null ;;\n\
                 *) exit 1 ;;\n\
                 esac\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// A tab whose backend stopped after a conversation (a crash, the
    /// process killed) starts again from its "stopped" card, on the same
    /// conversation: the composer is disabled while it's stopped, so this
    /// is the only way back short of closing the tab.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_backend_stopped_restarts_on_its_conversation(cx: &mut gpui::TestAppContext) {
        use gentle_core::transcript::NoticeLevel;

        let dir = temp_dir("stopped");
        let program = args_launcher(&dir);
        let conversation = dir.join("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        let started = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        });
        assert!(started, "the tab never started");
        stop(&view, cx);

        view.update_in(cx, |view, window, cx| {
            view.session_file = Some(conversation.clone());
            view.transcript
                .notice(NoticeLevel::Info, "an earlier turn".into());
            view.restart_stopped(window, cx);
        });
        let resumed = within(|| {
            cx.run_until_parked();
            log(&dir)
                .iter()
                .any(|line| line.contains(&format!("--session {}", conversation.display())))
        });
        assert!(
            resumed,
            "the stopped tab did not restart on its conversation"
        );
        view.read_with(cx, |view, _| assert!(view.backend.is_ready()));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The same card's Try again, on a backend that could not start: once
    /// what was missing is back, the tab starts.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_backend_could_not_start_tries_again(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("failed");
        let program = args_launcher(&dir);

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.status = BackendStatus::Failed("not installed".into());
            view.restart_stopped(window, cx);
        });
        let started = within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line.starts_with("rpc "))
        });
        assert!(started, "Try again did not start the backend");
        view.read_with(cx, |view, _| assert!(view.backend.is_ready()));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A local tab's agent runs only in this machine's server: with the
    /// server down, the tab fails saying why and starts no agent in the
    /// app. Its Try again asks the server again.
    #[cfg(unix)]
    #[gpui::test]
    fn a_local_tab_without_this_machine_s_server_fails_and_starts_no_agent(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;
        use crate::features::remote::{MachineState, set_this_machine};
        use gentle_core::remote_machines::{ServerTrouble, local_agent_error, server_missing};

        let dir = temp_dir("unserved");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        let missing = format!("{}.", server_missing(true));
        cx.update(|_, cx| {
            crate::features::remote::load(None, None, false, cx);
            set_this_machine(MachineState::Refused(missing.clone()), cx);
        });
        let failed_with = |expected: String, cx: &mut gpui::VisualTestContext| {
            let failed = within(|| {
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    matches!(&view.backend.status, BackendStatus::Failed(error) if *error == expected)
                })
            });
            let status = view.read_with(cx, |view, _| match &view.backend.status {
                BackendStatus::Failed(error) => format!("failed: {error}"),
                BackendStatus::Ready(_) => "an agent started".into(),
                _ => "not failed".into(),
            });
            assert!(failed, "the tab did not fail with {expected:?}: {status}");
            view.read_with(cx, |view, _| assert!(view.process().is_none()));
        };

        view.update_in(cx, |view, window, cx| {
            view.runs_on = Some(gentle_core::backend::Backend::Local);
            view.start(window, cx);
        });
        failed_with(local_agent_error(ServerTrouble::Down(&missing)), cx);

        let down = "could not start /opt/gentle-shell-server: Permission denied (os error 13).";
        cx.update(|_, cx| set_this_machine(MachineState::Unreachable(down.into()), cx));
        view.update_in(cx, |view, window, cx| view.restart_stopped(window, cx));
        failed_with(local_agent_error(ServerTrouble::Down(down)), cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Restart on a stopped local tab follows its session again while this
    /// machine's server still runs it (a fresh snapshot); restarting its
    /// agent would end its jobs and helpers. A session whose agent failed
    /// restarts, and one the server no longer lists opens anew, as before.
    #[cfg(unix)]
    #[gpui::test]
    fn restart_follows_again_a_session_this_machine_s_server_still_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;
        use pi_rpc::remote::relay::{Activity, SessionInfo};
        use std::io::BufRead as _;

        // The tab resolves a launcher before it asks the server.
        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::restart_follows_again_a_session_this_machine_s_server_still_runs",
            false,
        ) {
            return;
        }
        let dir = temp_dir("served");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        let sessions = vec![
            SessionInfo::named("running", "running"),
            SessionInfo {
                activity: Some(Activity::Error),
                error: Some("the agent exited with code 1".into()),
                ..SessionInfo::named("failed", "failed")
            },
        ];
        // What the server gets when the stopped tab of `served` restarts.
        let mut restart = |served: &str| {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let connection = pi_rpc::remote::Connection::plain(
                pi_rpc::remote::Stream::Unix(ours),
                "this machine".into(),
            )
            .unwrap();
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(theirs).lines() {
                    let Ok(line) = line else { break };
                    let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    // The tab's own requests to the agent don't count.
                    let kind = message["type"].as_str().unwrap_or_default();
                    if ["attach", "restart", "open"].contains(&kind) {
                        let session = message["session"].as_str().unwrap_or_default();
                        let _ = sent.send(format!("{kind} {session}").trim_end().to_string());
                    }
                }
            });
            cx.update(|_, cx| {
                crate::features::remote::serve_this_machine(connection, sessions.clone(), cx)
            });
            view.update_in(cx, |view, window, cx| {
                view.runs_on = Some(gentle_core::backend::Backend::Local);
                view.served = Some(served.into());
                view.backend.status = BackendStatus::Exited(None);
                view.restart_stopped(window, cx);
            });
            let mut asked = Vec::new();
            within(|| {
                cx.run_until_parked();
                asked.extend(received.try_iter());
                asked
                    .iter()
                    .any(|sent: &String| sent.starts_with("attach") || sent == "open")
            });
            asked
        };

        assert_eq!(restart("running"), ["attach running"]);
        assert_eq!(restart("failed"), ["restart failed", "attach failed"]);
        assert_eq!(restart("gone"), ["open"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A reopened tab (⇧⌘T) follows again the session its server keeps
    /// running hidden after the tab closed, which no list shows; once the
    /// server stopped it, the tab opens its conversation anew.
    #[cfg(unix)]
    #[gpui::test]
    fn a_reopened_tab_follows_again_the_closed_session_its_server_keeps(
        cx: &mut gpui::TestAppContext,
    ) {
        use pi_rpc::remote::relay::SessionInfo;
        use std::io::BufRead as _;

        // The tab resolves a launcher before it asks the server.
        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::a_reopened_tab_follows_again_the_closed_session_its_server_keeps",
            false,
        ) {
            return;
        }
        let dir = temp_dir("reopened");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        // What the server gets when the reopened tab of `served` starts.
        let mut reopen = |served: &str, sessions: Vec<SessionInfo>| {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let connection = pi_rpc::remote::Connection::plain(
                pi_rpc::remote::Stream::Unix(ours),
                "this machine".into(),
            )
            .unwrap();
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(theirs).lines() {
                    let Ok(line) = line else { break };
                    let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    let kind = message["type"].as_str().unwrap_or_default();
                    if ["attach", "restart", "open"].contains(&kind) {
                        let session = message["session"].as_str().unwrap_or_default();
                        let _ = sent.send(format!("{kind} {session}").trim_end().to_string());
                    }
                }
            });
            cx.update(|_, cx| {
                crate::features::remote::serve_this_machine(connection, sessions, cx)
            });
            // Hidden from every list a person sees.
            let shown = cx.update(|_, cx| {
                crate::features::remote::get(cx).unwrap().machines()[0]
                    .sessions
                    .len()
            });
            assert_eq!(shown, 0);
            view.update_in(cx, |view, window, cx| {
                view.runs_on = Some(gentle_core::backend::Backend::Local);
                view.follow_served(Some(served.into()));
                view.start(window, cx);
            });
            let mut asked = Vec::new();
            within(|| {
                cx.run_until_parked();
                asked.extend(received.try_iter());
                asked
                    .iter()
                    .any(|sent: &String| sent.starts_with("attach") || sent == "open")
            });
            asked
        };

        let closed = SessionInfo {
            closed: true,
            ..SessionInfo::named("closed", "closed")
        };
        assert_eq!(reopen("closed", vec![closed]), ["attach closed"]);
        assert_eq!(reopen("closed", Vec::new()), ["open"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A WSL distro or a command backend still runs its agent from the
    /// app, whatever this machine's server does.
    #[cfg(unix)]
    #[gpui::test]
    fn a_command_backend_runs_its_agent_from_the_app_with_the_server_down(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::features::remote::{MachineState, set_this_machine};

        let dir = temp_dir("command-unserved");
        let program = args_launcher(&dir);
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        cx.update(|_, cx| {
            crate::features::remote::load(None, None, false, cx);
            set_this_machine(MachineState::Unreachable("down.".into()), cx);
        });
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        let started = within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line.starts_with("rpc "))
        });
        assert!(started, "the command backend did not start");
        view.read_with(cx, |view, _| assert!(view.process().is_some()));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A stand-in backend that answers every command with success.
    #[cfg(unix)]
    fn echo_backend(dir: &std::path::Path) -> pi_rpc::LaunchSpec {
        let script = r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  printf '{"type":"response","id":"%s","command":"x","success":true,"data":{}}\n' "$id"
done"#;
        pi_rpc::LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: dir.to_path_buf(),
            env: Vec::new(),
            launcher: "/bin/sh".into(),
            bundled: None,
        }
    }

    /// A local tab's request is answered through its backend, and an answer
    /// that comes after another backend replaced that one is dropped: it
    /// belongs to a conversation the tab no longer shows.
    #[cfg(unix)]
    #[gpui::test]
    fn an_answer_applies_only_while_its_backend_is_the_tabs(cx: &mut gpui::TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = temp_dir("answers");
        let spec = echo_backend(&dir);
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = super::SessionView::new(dir.clone(), None, window, cx, false);
            view.start_stand_in(&spec, window, cx);
            view
        });
        let applied: Rc<RefCell<Vec<&str>>> = Rc::default();
        let ask = |name: &'static str, view: &mut super::SessionView, cx: &mut gpui::Context<_>| {
            let applied = applied.clone();
            view.request(
                serde_json::json!({"type": "echo"}),
                cx,
                move |_, result, _| {
                    assert!(result.is_ok(), "{result:?}");
                    applied.borrow_mut().push(name);
                },
            );
        };
        let settle = |cx: &mut gpui::VisualTestContext, done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !done() {
                assert!(std::time::Instant::now() < deadline, "never answered");
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        view.update(cx, |view, cx| ask("first", view, cx));
        settle(cx, &|| applied.borrow().len() == 1);

        // The first backend stays alive, so its answer does come.
        let first = view.read_with(cx, |view, _| view.process()).unwrap();
        view.update_in(cx, |view, window, cx| {
            ask("replaced", view, cx);
            view.start_stand_in(&spec, window, cx);
        });
        // Its pipe keeps order: once this is answered, so was the request.
        smol::block_on(first.request(serde_json::json!({"type": "marker"}))).unwrap();
        cx.run_until_parked();
        view.update(cx, |view, cx| ask("second", view, cx));
        settle(cx, &|| applied.borrow().len() == 2);
        assert_eq!(*applied.borrow(), ["first", "second"]);

        first.shutdown(std::time::Duration::ZERO);
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
