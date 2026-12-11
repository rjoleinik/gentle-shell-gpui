//! Where agents run (`gentle_core::backend`): the choice saved in the app's
//! `settings.json`, the WSL distro a project folder implies, that
//! environment's login PATH and Gentle Shell homes, the WSL distros on this
//! computer, and what runs through it: `gentle-shell` (agent tabs and its
//! commands), terminals and `git`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use gentle_core::backend::{self, Backend, Distro};
use gpui_kit::App;
use serde_json::Value;

/// How long the backend may take to answer a probe: a stopped WSL distro
/// or VM boots first.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// The saved choice, read once: `git` asks for it on every refresh.
static SAVED: RwLock<Option<Backend>> = RwLock::new(None);

/// Read the backend's homes, if agents run in one, in the background. That
/// asks its `gentle-shell --version` through [`launch_spec`], which also
/// keeps what the first tab there needs (its login PATH, its
/// `gentle-shell`); a tab starting meanwhile waits for those probes in
/// flight ([`Probed`]) instead of asking again.
///
/// Lock order, never the reverse: [`SYNCING`] → a [`SHELLS`] key's probe →
/// a [`PATHS`] key's probe (`own_shell` asks through `run`, which reads
/// `login_path`). [`SYNCED`], [`HOMES_OF`], each cache's kept answers and
/// its map of per-key probe locks are only held briefly, with nothing taken
/// inside them.
pub fn init(cx: &mut App) {
    cx.background_executor()
        .spawn(async {
            sync_homes();
        })
        .detach();
}

/// The backend new agent tabs use; [`Backend::Local`] when none is saved.
pub fn saved() -> Backend {
    if let Some(known) = SAVED.read().ok().and_then(|saved| saved.clone()) {
        return known;
    }
    let choice = crate::shared::themes::store_path()
        .and_then(|path| crate::shared::themes::read_key(&path, backend::KEY))
        .map_or_else(Backend::default, |value| Backend::from_json(&value));
    if let Ok(mut saved) = SAVED.write() {
        *saved = Some(choice.clone());
    }
    choice
}

/// Save the backend new agent tabs use (`null` for this computer).
pub fn save(choice: &Backend) -> std::io::Result<()> {
    let path = crate::shared::themes::store_path()
        .ok_or_else(|| std::io::Error::other("no data folder"))?;
    crate::shared::themes::write_key(&path, backend::KEY, choice.to_json().unwrap_or(Value::Null))?;
    if let Ok(mut saved) = SAVED.write() {
        *saved = Some(choice.clone());
    }
    Ok(())
}

/// Where work rooted at `cwd` runs: the distro of a folder under
/// `\\wsl.localhost\<distro>\`, else the saved choice.
pub fn for_tab(cwd: &Path) -> Backend {
    Backend::for_folder(&cwd.to_string_lossy()).unwrap_or_else(saved)
}

/// How `choice` reads `path`, a path on this computer, or why it can't.
fn reach(choice: &Backend, path: &Path) -> Result<String> {
    choice.path(&path.to_string_lossy()).ok_or_else(|| {
        anyhow!(
            "{} can't reach {}. Open the project from a folder it can reach.",
            choice.label(),
            path.display()
        )
    })
}

/// The launch of an agent tab's `gentle-shell --mode rpc` in `cwd` on
/// `choice`, with `env` set and each `files` variable naming a host file as
/// the backend reads it. Blocking: a backend's first launch asks for its
/// login PATH.
pub fn launch_spec(
    choice: &Backend,
    cwd: &Path,
    env: &[(String, String)],
    files: &[(String, &Path)],
) -> Result<pi_rpc::LaunchSpec> {
    let folder = reach(choice, cwd)?;
    let Some(launch) = choice.launch(&folder) else {
        let mut spec = pi_rpc::resolve_backend(cwd)?;
        spec.env
            .extend(env.iter().map(|(k, v)| (k.clone(), v.into())));
        spec.env.extend(
            files
                .iter()
                .map(|(k, p)| (k.clone(), p.as_os_str().to_owned())),
        );
        // Their commands (`gentle-browser`, …) find this app by its record,
        // not by the data folder an agent home implies (its own `%APPDATA%`
        // on Windows). Only programs on this computer reach its loopback
        // port, so backends don't get it.
        if let Some(record) = crate::platform::instance::record_path() {
            spec.env.push((
                crate::platform::instance::AGENT_ENV.into(),
                record.into_os_string(),
            ));
        }
        return Ok(spec);
    };
    // Files the agent shares with the app while it runs (its canvas) are read
    // in place; the backend must see them.
    let mut all = env.to_vec();
    for (key, file) in files {
        all.push((key.clone(), reach(choice, file)?));
    }
    let path = login_path(choice);
    // WSL appends Windows' PATH: an agent there must not start Windows'
    // install through interop (its packages load over 9P, minutes slower).
    if let Some(found) = own_shell(choice)
        && backend::is_windows_file(&found)
    {
        return Err(anyhow!(
            "Only Windows' gentle-shell is visible from {} ({found}). Install it there: \
             Setup & requirements has the command.",
            choice.label()
        ));
    }
    pi_rpc::remote_backend(&launch, path.as_deref(), &all, |file| stage(choice, file))
}

/// Where `gentle-shell` is in each backend, for tab starts.
static SHELLS: LazyLock<Probed<Backend, Option<String>>> = LazyLock::new(Probed::new);

/// Where `gentle-shell` is in `choice`, asked once per backend for tab
/// starts and Settings ([`forget_paths`] asks again).
pub fn own_shell(choice: &Backend) -> Option<String> {
    SHELLS.get_or_probe(choice, || gentle_shell_path(choice))
}

/// A file the app gives every agent (its instructions, its extensions),
/// copied into `choice`, which may not see this computer's files (a
/// container): its path there, `~/.cache/gentle-shell-gpui/<hash>-<name>`.
/// Named by content, so app versions side by side never mix; copied once.
fn stage(choice: &Backend, file: &Path) -> Option<String> {
    static STAGED: LazyLock<Mutex<HashSet<(Backend, String)>>> = LazyLock::new(Mutex::default);
    let bytes = std::fs::read(file).ok()?;
    let hash = {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        hasher.finish()
    };
    let home = remote_home(choice)?;
    let name = file.file_name()?.to_string_lossy();
    let there = format!("{home}/.cache/gentle-shell-gpui/{hash:016x}-{name}");
    let key = (choice.clone(), there.clone());
    if STAGED.lock().ok()?.contains(&key) {
        return Some(there);
    }
    put_file(choice, file, &there, false).ok()?;
    STAGED.lock().ok()?.insert(key);
    Some(there)
}

/// How long a copy into the backend may take (Engram, uv, Tower's source:
/// tens of MB); a backend that hangs fails the step instead of holding it.
const COPY_TIMEOUT: Duration = Duration::from_secs(300);

/// Copy `file` from this computer to `there` (absolute) in `choice`,
/// executable when `executable`. Written beside and moved in, so whatever
/// reads it meanwhile never sees half. Blocking, within [`COPY_TIMEOUT`].
pub fn put_file(
    choice: &Backend,
    file: &Path,
    there: &str,
    executable: bool,
) -> Result<(), String> {
    let mode = if executable { "chmod 755" } else { "true" };
    let script =
        format!(r#"mkdir -p "${{1%/*}}" && cat > "$1.$$" && {mode} "$1.$$" && mv -f "$1.$$" "$1""#);
    let mut command = in_root(choice, &["sh", "-c", &script, "sh", there])
        .ok_or("Agents run on this computer.")?;
    command
        .stdin(std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?)
        .stderr(std::process::Stdio::null());
    match pi_rpc::output_within(&mut command, COPY_TIMEOUT) {
        Some((true, _)) => Ok(()),
        Some((false, _)) => Err(format!("Couldn't write {there} on {}.", choice.label())),
        None => Err(format!(
            "{} didn't answer while copying {there}.",
            choice.label()
        )),
    }
}

/// Copy the folder `dir` from this computer to `there` (absolute) in
/// `choice`, replacing what was there in one step, as a tar stream: only
/// `tar` is needed there. Unix file modes travel; Windows has none, so the
/// caller marks what must run. Blocking.
pub fn put_dir(choice: &Backend, dir: &Path, there: &str) -> Result<(), String> {
    let script = r#"rm -rf "$1.part" && mkdir -p "$1.part" && tar -xf - --no-same-owner -C "$1.part" && rm -rf "$1" && mv "$1.part" "$1""#;
    let mut command = in_root(choice, &["sh", "-c", script, "sh", there])
        .ok_or("Agents run on this computer.")?;
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't reach {}: {e}", choice.label()))?;
    let stdin = child.stdin.take().ok_or("no input")?;
    let dir = dir.to_path_buf();
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        let mut tar = tar::Builder::new(stdin);
        tar.follow_symlinks(false);
        tar.append_dir_all(".", &dir)?;
        tar.into_inner().map(drop)
    });
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Couldn't reach {}: {e}", choice.label()))?;
    let written = writer.join().map_err(|_| "The copy stopped.".to_string())?;
    match (out.status.success(), written) {
        (true, Ok(())) => Ok(()),
        (_, Err(e)) => Err(format!("Couldn't copy into {}: {e}", choice.label())),
        (false, _) => Err(format!(
            "Couldn't unpack into {there} on {}: {}",
            choice.label(),
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// `argv` in `choice` from its root folder with its login PATH, for the
/// caller to run (and log); `None` on this computer.
pub fn in_root(choice: &Backend, argv: &[&str]) -> Option<Command> {
    let mut launch = choice.launch("/")?;
    launch.push("env".to_string());
    launch.extend(login_path(choice).map(|path| format!("PATH={path}")));
    launch.extend(argv.iter().map(|arg| arg.to_string()));
    let (program, args) = launch.split_first()?;
    let mut command = pi_rpc::command(program);
    // This computer's PATH finds the launcher (wsl.exe, orb, docker); the
    // backend's travels as an argument.
    command.args(args).env("PATH", pi_rpc::child_path());
    Some(command)
}

/// `argv` in the folder `cwd` where its agents run, with that backend's
/// login PATH; `None` when they run on this computer.
pub fn in_folder(cwd: &Path, argv: &[&str]) -> Option<Command> {
    let choice = for_tab(cwd);
    let mut launch = choice.launch(&reach(&choice, cwd).ok()?)?;
    launch.push("env".to_string());
    launch.extend(login_path(&choice).map(|path| format!("PATH={path}")));
    launch.extend(argv.iter().map(|arg| arg.to_string()));
    let (program, args) = launch.split_first()?;
    let mut command = pi_rpc::command(program);
    command.args(args);
    Some(command)
}

/// Where the app keeps what it installs in `choice` (Java, Maestro):
/// `~/.local/share/gentle-shell-gpui` there.
pub fn toolchain(choice: &Backend) -> Option<String> {
    Some(format!(
        "{}/.local/share/gentle-shell-gpui",
        remote_home(choice)?
    ))
}

/// `choice`'s machine as `std::env::consts::ARCH` names it (`x86_64`,
/// `aarch64`), for downloads built for it.
pub fn arch(choice: &Backend) -> Option<&'static str> {
    let (_, out) = run_in(choice, &["uname".to_string(), "-m".to_string()])?;
    match out.trim() {
        "x86_64" | "amd64" => Some("x86_64"),
        "aarch64" | "arm64" => Some("aarch64"),
        _ => None,
    }
}

/// The backend user's home folder, as the backend reads it, asked once per
/// backend. Blocking.
pub fn remote_home(choice: &Backend) -> Option<String> {
    static HOMES: LazyLock<Mutex<HashMap<Backend, String>>> = LazyLock::new(Mutex::default);
    if let Some(home) = HOMES.lock().ok()?.get(choice) {
        return Some(home.clone());
    }
    let (ok, home) = run_in(
        choice,
        &["sh", "-c", r#"printf %s "$HOME""#].map(str::to_string),
    )?;
    let home = home.trim().trim_end_matches('/').to_string();
    if !ok || !home.starts_with('/') {
        return None;
    }
    HOMES.lock().ok()?.insert(choice.clone(), home.clone());
    Some(home)
}

/// `gentle-shell` where `cwd`'s agents run, for its own commands in that
/// folder (`install -l`, `upgrade`): [`pi_rpc::LaunchSpec::launcher_command`]
/// runs them. Blocking, like [`launch_spec`].
pub fn shell_spec(cwd: &Path) -> Result<pi_rpc::LaunchSpec> {
    launch_spec(&for_tab(cwd), cwd, &[], &[])
}

/// `gentle-shell` where new agent tabs run, for commands about the
/// installation (`--version`, `setup`, `install`): from the user's home
/// here, or the backend's root, which every backend has (a container may not
/// see this computer's home). Blocking, like [`launch_spec`].
pub fn home_shell_spec() -> Result<pi_rpc::LaunchSpec> {
    match saved() {
        Backend::Local => {
            pi_rpc::resolve_backend(&dirs::home_dir().unwrap_or_else(std::env::temp_dir))
        }
        choice => launch_spec(&choice, Path::new("/"), &[], &[]),
    }
}

/// A folder work runs in: one on this computer, run where its agents run
/// ([`for_tab`]), or one on another machine (a path there, as its server
/// reads it), run there by that machine's server for a tab following one
/// of its sessions. Its path reads as the folder's ([`Path`]); a path on
/// another machine is never one on this computer, so nothing here reads it
/// from this computer's disk.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Folder {
    path: PathBuf,
    machine: Option<crate::features::remote::Runner>,
}

impl Folder {
    /// `path`, on this computer.
    pub fn here(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            machine: None,
        }
    }

    /// `path` on the machine `machine` runs programs on.
    pub fn on(machine: crate::features::remote::Runner, path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            machine: Some(machine),
        }
    }

    /// Another path on the same machine.
    pub fn at(&self, path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            machine: self.machine.clone(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `relative` inside it, as its machine reads paths: on another
    /// machine with `/` whatever this computer joins its own with
    /// ([`gentle_core::remote_path`]); here as [`Path::join`] does. It
    /// stands for the `Path` one the folder derefs to, so another machine's
    /// folder is never joined with `\` on Windows.
    pub fn join(&self, relative: impl AsRef<Path>) -> PathBuf {
        if !self.is_remote() {
            return self.path.join(relative);
        }
        PathBuf::from(gentle_core::remote_path::join(
            &self.path.to_string_lossy(),
            &relative.as_ref().to_string_lossy(),
        ))
    }

    /// The other machine it is on; `None` on this computer.
    pub fn machine(&self) -> Option<&crate::features::remote::Runner> {
        self.machine.as_ref()
    }

    /// Whether it is on another machine.
    pub fn is_remote(&self) -> bool {
        self.machine.is_some()
    }
}

impl std::ops::Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

/// What every git the app runs gets first: no file-system monitor. With
/// `core.fsmonitor` on (Git for Windows offers it at install), one `git
/// status` starts a `git fsmonitor--daemon` that outlives the command and
/// the app, watching the whole folder; the app's polls left one behind in
/// every repository and worktree it showed, each working through every file
/// a build or test writes. The person's own git keeps theirs.
pub const NO_DAEMON: [&str; 2] = ["-c", "core.fsmonitor=false"];

/// `git` for the repository at `cwd`, run where `cwd`'s agents run (in a
/// WSL distro instead of over `\\wsl.localhost`, which is slow), with `env`
/// set and [`NO_DAEMON`]; the caller adds the arguments. A folder the
/// backend can't reach runs on this computer, the only place that can read
/// it.
pub fn git(cwd: &Path, env: &[(&str, &str)]) -> Command {
    let choice = for_tab(cwd);
    let launch = reach(&choice, cwd)
        .ok()
        .and_then(|folder| choice.launch(&folder));
    let mut command = match launch.as_deref() {
        Some([program, args @ ..]) => {
            let mut command = pi_rpc::command(program);
            command
                .args(args)
                .arg("env")
                .args(env.iter().map(|(key, value)| format!("{key}={value}")))
                .arg("git");
            command
        }
        _ => {
            let mut command = pi_rpc::command("git");
            command.current_dir(cwd).envs(env.iter().copied());
            command
        }
    };
    command.args(NO_DAEMON);
    command
}

/// A path `git` printed for the repository at `cwd` (its top level, a
/// worktree), as this computer reads it: in the same form as `cwd`, which
/// Windows canonicalizes to `\\?\UNC\wsl.localhost\…`, so prefixes compare.
pub fn host_path(cwd: &Path, printed: &str) -> PathBuf {
    let host = for_tab(cwd).host_path(printed);
    match host.strip_prefix(r"\\") {
        Some(share) if cwd.to_string_lossy().starts_with(r"\\?\UNC\") => {
            PathBuf::from(format!(r"\\?\UNC\{share}"))
        }
        _ => PathBuf::from(host),
    }
}

/// `host`, a path on this computer, as the backend that runs work rooted at
/// `cwd` reads it (for `git worktree add <folder>`); as it is when the
/// backend can't reach it.
pub fn there(cwd: &Path, host: &Path) -> String {
    let host = host.to_string_lossy();
    for_tab(cwd)
        .path(&host)
        .unwrap_or_else(|| host.into_owned())
}

/// The argv of a terminal in `cwd` where its agents run: the backend's
/// login shell there; `None` on this computer. The user's home here (where
/// Setup opens its terminal) is the user's home there, not
/// `/mnt/c/Users/…`.
pub fn terminal(cwd: &Path) -> Option<Vec<String>> {
    let choice = for_tab(cwd);
    if dirs::home_dir().as_deref() == Some(cwd) {
        return choice.terminal("~");
    }
    choice.terminal(&reach(&choice, cwd).ok()?)
}

/// Read a file of the saved backend, `path` as the backend sees it: through
/// `\\wsl.localhost` for a WSL distro, with `cat` through a command.
/// Blocking.
pub fn read(choice: &Backend, path: &str) -> Option<String> {
    match choice {
        Backend::Local => std::fs::read_to_string(path).ok(),
        Backend::Wsl { .. } => std::fs::read_to_string(choice.host_path(path)).ok(),
        Backend::Command { .. } => run_in(choice, &["cat".to_string(), path.to_string()])
            .filter(|(ok, _)| *ok)
            .map(|(_, text)| text),
    }
}

/// Run `program` with `args` on `choice` with its login PATH: whether it
/// succeeded, and its output (stdout). Blocking, within the probe timeout.
pub fn run(choice: &Backend, program: &str, args: &[&str]) -> Option<(bool, String)> {
    let mut argv = vec!["env".to_string()];
    argv.extend(login_path(choice).map(|path| format!("PATH={path}")));
    argv.push(program.to_string());
    argv.extend(args.iter().map(|arg| arg.to_string()));
    run_in(choice, &argv)
}

/// The backend whose homes the app last pointed at ([`sync_homes`]).
static SYNCED: Mutex<Option<Backend>> = Mutex::new(None);

/// Held while the homes are being pointed at, so a reader that waits for
/// them ([`ensure_homes`]) waits for a sync in flight instead of asking
/// `gentle-shell --version` a second time.
static SYNCING: Mutex<()> = Mutex::new(());

/// The backend whose agent home `pi_rpc::resolve_homes` names: the one
/// [`use_home`] last pointed the app at, `None` for this computer's own.
static HOMES_OF: Mutex<Option<Backend>> = Mutex::new(None);

/// Point the app at the saved backend's Gentle Shell homes ([`use_home`]).
/// Blocking: it asks `gentle-shell --version` there.
pub fn sync_homes() {
    let _one = SYNCING.lock().unwrap_or_else(|e| e.into_inner());
    sync_homes_now();
}

/// [`sync_homes`], with [`SYNCING`] held by the caller.
fn sync_homes_now() {
    let choice = saved();
    let home = match choice {
        Backend::Local => None,
        _ => crate::features::setup::launcher_home(),
    };
    use_home(&choice, home.as_deref());
    if let Ok(mut synced) = SYNCED.lock() {
        *synced = Some(choice);
    }
}

/// [`sync_homes`] unless the app already reads the saved backend's homes,
/// so a screen that reads them never shows this computer's by mistake.
/// Blocking.
pub fn ensure_homes() {
    let _one = SYNCING.lock().unwrap_or_else(|e| e.into_inner());
    let current = SYNCED.lock().ok().and_then(|synced| synced.clone());
    if current.as_ref() != Some(&saved()) {
        sync_homes_now();
    }
}

/// The text of the agent home's `settings.json` where `choice` runs agents,
/// when this computer reads that home: its own for this computer, a WSL
/// distro's through `\\wsl.localhost` once the app points at it; `None`
/// otherwise (a command backend, another backend than the saved one, a
/// missing file). Blocking: waits for the saved backend's homes.
pub fn agent_settings(choice: &Backend) -> Option<String> {
    // Only this computer's home and a WSL distro's ([`use_home`]) are read
    // here: don't wait for a sync that can't make `choice`'s readable.
    if !matches!(choice, Backend::Local | Backend::Wsl { .. }) {
        return None;
    }
    if *choice == saved() {
        ensure_homes();
    }
    let homes_of = HOMES_OF.lock().ok()?.clone();
    let reads = match &homes_of {
        Some(backend) => backend == choice,
        None => *choice == Backend::Local,
    };
    if !reads {
        return None;
    }
    std::fs::read_to_string(pi_rpc::resolve_homes().agent.join("settings.json")).ok()
}

/// Use `home`, the agent dir `gentle-shell --version` names in `choice`, as
/// the app's Gentle Shell home when this computer reaches it (a WSL
/// distro's, through `\\wsl.localhost`), so Configuration, sessions and
/// usage read the files the agents use; this computer's own otherwise.
pub fn use_home(choice: &Backend, home: Option<&str>) {
    let homes = matches!(choice, Backend::Wsl { .. })
        .then_some(home)
        .flatten()
        .map(|dir| PathBuf::from(choice.host_path(dir)))
        .filter(|dir| dir.is_dir())
        .map(pi_rpc::backend_homes);
    if let Ok(mut homes_of) = HOMES_OF.lock() {
        *homes_of = homes.is_some().then(|| choice.clone());
    }
    pi_rpc::use_backend_homes(homes);
}

/// Each backend's login PATH, asked once and kept.
static PATHS: LazyLock<Probed<Backend, Option<String>>> = LazyLock::new(Probed::new);

/// Ask the login PATHs (and what they find) again: something was
/// installed there.
pub fn forget_paths() {
    PATHS.forget();
    SHELLS.forget();
    if let Ok(mut versions) = VERSIONS.lock() {
        versions.clear();
    }
}

/// A backend's `gentle-shell` version and when it was asked.
type Asked = (Instant, Option<String>);

/// Each backend's [`Asked`] version: every `--version` there starts Node in
/// the backend.
static VERSIONS: LazyLock<Mutex<HashMap<Backend, Asked>>> = LazyLock::new(Mutex::default);

/// How old a backend's version may be before [`installed_shell_version`]
/// asks it again.
const RECHECK: Duration = Duration::from_secs(10 * 60);

/// The version of the `gentle-shell` `spec` runs on `choice`: cached per
/// launcher here, per backend there (Setup's checks ask again).
pub fn shell_version(choice: &Backend, spec: &pi_rpc::LaunchSpec) -> Option<String> {
    if *choice == Backend::Local {
        return pi_rpc::backend_version(spec);
    }
    if let Some((_, known)) = VERSIONS.lock().ok()?.get(choice) {
        return known.clone();
    }
    let version = pi_rpc::backend_version(spec);
    VERSIONS
        .lock()
        .ok()?
        .insert(choice.clone(), (Instant::now(), version.clone()));
    version
}

/// The version a tab started now on `choice` in `cwd` would run, to notice
/// Gentle Shell updated outside the app. Here the launcher's file stamp
/// keeps this to a few file reads until it changes; a backend is asked
/// again once its answer is [`RECHECK`] old. Blocking.
pub fn installed_shell_version(choice: &Backend, cwd: &Path) -> Option<String> {
    if *choice != Backend::Local {
        let mut versions = VERSIONS.lock().ok()?;
        if versions
            .get(choice)
            .is_some_and(|(asked, _)| asked.elapsed() >= RECHECK)
        {
            versions.remove(choice);
            drop(versions);
            // An update can move the launcher too.
            SHELLS.forget_one(choice);
        }
    }
    let spec = launch_spec(choice, cwd, &[], &[]).ok()?;
    shell_version(choice, &spec)
}

/// Whether Settings' update is replacing Gentle Shell right now: the change
/// on disk is its own, and it restarts the tabs when it ends.
static UPGRADING: AtomicBool = AtomicBool::new(false);

pub fn upgrading() -> bool {
    UPGRADING.load(Ordering::Relaxed)
}

/// Held while Settings' update runs; see [`upgrading`].
pub struct Upgrading(());

impl Upgrading {
    pub fn begin() -> Self {
        UPGRADING.store(true, Ordering::Relaxed);
        Self(())
    }
}

impl Drop for Upgrading {
    fn drop(&mut self) {
        UPGRADING.store(false, Ordering::Relaxed);
    }
}

/// The backend's login PATH, asked once per backend and kept.
fn login_path(choice: &Backend) -> Option<String> {
    PATHS.get_or_probe(choice, || {
        run_in(choice, &backend::path_probe()).and_then(|(_, out)| backend::parse_path_probe(&out))
    })
}

/// Run `argv` on `choice` from its root folder, within [`PROBE_TIMEOUT`]:
/// whether it succeeded, and its output.
fn run_in(choice: &Backend, argv: &[String]) -> Option<(bool, String)> {
    let mut launch = choice.launch("/")?;
    launch.extend(argv.iter().cloned());
    let (program, args) = launch.split_first()?;
    let mut command = pi_rpc::command(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    pi_rpc::output_within(&mut command, PROBE_TIMEOUT)
}

/// Where `gentle-shell` is on `choice`'s login PATH; in WSL it may be a
/// Windows install seen through interop ([`backend::is_windows_file`]).
pub fn gentle_shell_path(choice: &Backend) -> Option<String> {
    run(choice, "sh", &["-c", "command -v gentle-shell"])
        .filter(|(ok, _)| *ok)
        .map(|(_, out)| out.trim().to_string())
        .filter(|path| !path.is_empty())
}

/// Whether `choice` has its own `gentle-shell` (a Windows one reached
/// through WSL interop doesn't count).
pub fn has_gentle_shell(choice: &Backend) -> bool {
    gentle_shell_path(choice).is_some_and(|path| !backend::is_windows_file(&path))
}

/// This computer's WSL distros (`wsl.exe --list --verbose`); empty without
/// WSL, and anywhere but Windows.
pub fn wsl_distros() -> Vec<Distro> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut command = pi_rpc::command("wsl.exe");
    command
        .args(["--list", "--verbose"])
        // UTF-8 output on current WSL; `parse_distros` copes with UTF-16 too.
        .env("WSL_UTF8", "1")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    pi_rpc::output_within(&mut command, PROBE_TIMEOUT)
        .filter(|(ok, _)| *ok)
        .map(|(_, out)| backend::parse_distros(&out))
        .unwrap_or_default()
}

/// A per-backend cache of a probe asked once ([`login_path`], [`own_shell`]).
/// Single-flight: a caller that finds a probe in flight waits for it and
/// reads its answer instead of asking again. `known` is only held briefly,
/// never across a probe, so [`Probed::forget`] never waits on one; an answer
/// from a probe started before a forget is returned but not kept.
struct Probed<K, V> {
    /// One lock per key, held across check, probe and insert, so callers
    /// asking the same key share one probe and other keys don't wait on it.
    probing: Mutex<HashMap<K, Arc<Mutex<()>>>>,
    known: Mutex<HashMap<K, V>>,
    /// Bumped by [`Probed::forget`], with `known` held.
    generation: AtomicU64,
}

impl<K: std::hash::Hash + Eq + Clone, V: Clone> Probed<K, V> {
    fn new() -> Self {
        Self {
            probing: Mutex::default(),
            known: Mutex::default(),
            generation: AtomicU64::new(0),
        }
    }

    /// `key`'s kept answer, else `probe`'s (kept). Blocking only while
    /// another caller probes the same key.
    fn get_or_probe(&self, key: &K, probe: impl FnOnce() -> V) -> V {
        if let Some(known) = self.known().get(key) {
            return known.clone();
        }
        let slot = self
            .probing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone();
        let _one = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = self.known().get(key) {
            return known.clone();
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let found = probe();
        let mut known = self.known();
        if self.generation.load(Ordering::SeqCst) == generation {
            known.insert(key.clone(), found.clone());
        }
        found
    }

    /// Ask `key` again next time; a probe in flight now (of any key) isn't
    /// kept, which only costs that key one more probe.
    fn forget_one(&self, key: &K) {
        let mut known = self.known();
        self.generation.fetch_add(1, Ordering::SeqCst);
        known.remove(key);
    }

    /// Ask again next time; a probe in flight now isn't kept.
    fn forget(&self) {
        let mut known = self.known();
        self.generation.fetch_add(1, Ordering::SeqCst);
        known.clear();
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<K, V>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_known_answer_does_not_wait_for_another_backends_probe() {
        let cache = Arc::new(Probed::<String, Option<String>>::new());
        cache.get_or_probe(&"Ubuntu".to_string(), || Some("/usr/bin".to_string()));
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let slow = {
            let (cache, started, release) = (cache.clone(), started.clone(), release.clone());
            std::thread::spawn(move || {
                cache.get_or_probe(&"docker-desktop".to_string(), || {
                    started.wait();
                    release.wait();
                    None
                })
            })
        };
        started.wait();
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let cache = cache.clone();
            std::thread::spawn(move || {
                let _ = tx.send(cache.get_or_probe(&"Ubuntu".to_string(), || None));
            });
        }
        let hit = rx.recv_timeout(Duration::from_millis(500));
        release.wait();
        slow.join().unwrap();
        assert_eq!(
            hit.expect("a kept answer returns while another backend probes")
                .as_deref(),
            Some("/usr/bin")
        );
    }

    #[test]
    fn another_backends_probe_runs_beside_a_slow_one() {
        let cache = Arc::new(Probed::<String, Option<String>>::new());
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let slow = {
            let (cache, started, release) = (cache.clone(), started.clone(), release.clone());
            std::thread::spawn(move || {
                cache.get_or_probe(&"docker-desktop".to_string(), || {
                    started.wait();
                    release.wait();
                    None
                })
            })
        };
        started.wait();
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let cache = cache.clone();
            std::thread::spawn(move || {
                let _ = tx.send(
                    cache.get_or_probe(&"Ubuntu".to_string(), || Some("/usr/bin".to_string())),
                );
            });
        }
        let other = rx.recv_timeout(Duration::from_millis(500));
        release.wait();
        slow.join().unwrap();
        assert_eq!(
            other
                .expect("another backend probes without waiting")
                .as_deref(),
            Some("/usr/bin")
        );
    }

    #[test]
    fn forgetting_one_backend_keeps_the_others() {
        let cache = Probed::<String, Option<String>>::new();
        cache.get_or_probe(&"Ubuntu".to_string(), || Some("/a".to_string()));
        cache.get_or_probe(&"Debian".to_string(), || Some("/b".to_string()));
        cache.forget_one(&"Ubuntu".to_string());
        assert_eq!(
            cache
                .get_or_probe(&"Ubuntu".to_string(), || Some("/new".to_string()))
                .as_deref(),
            Some("/new"),
            "the forgotten backend is asked again"
        );
        assert_eq!(
            cache
                .get_or_probe(&"Debian".to_string(), || None)
                .as_deref(),
            Some("/b"),
            "the others keep their answer"
        );
    }

    #[test]
    fn a_same_key_waiter_after_forget_probes_again_and_keeps_the_fresh_answer() {
        let cache = Arc::new(Probed::<String, Option<String>>::new());
        let probes = Arc::new(AtomicUsize::new(0));
        let (started, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let key = "Ubuntu".to_string();
        let first = {
            let (cache, started, release, probes, key) = (
                cache.clone(),
                started.clone(),
                release.clone(),
                probes.clone(),
                key.clone(),
            );
            std::thread::spawn(move || {
                cache.get_or_probe(&key, || {
                    probes.fetch_add(1, Ordering::SeqCst);
                    started.wait();
                    release.wait();
                    Some("stale".to_string())
                })
            })
        };
        started.wait();
        let waiter = {
            let (cache, probes, key) = (cache.clone(), probes.clone(), key.clone());
            std::thread::spawn(move || {
                cache.get_or_probe(&key, || {
                    probes.fetch_add(1, Ordering::SeqCst);
                    Some("fresh".to_string())
                })
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        cache.forget();
        release.wait();
        assert_eq!(first.join().unwrap().as_deref(), Some("stale"));
        assert_eq!(waiter.join().unwrap().as_deref(), Some("fresh"));
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert_eq!(
            cache
                .get_or_probe(&key, || Some("third".to_string()))
                .as_deref(),
            Some("fresh")
        );
    }

    #[test]
    fn many_callers_of_one_key_share_one_probe() {
        let cache = Arc::new(Probed::<String, u32>::new());
        let probes = Arc::new(AtomicUsize::new(0));
        let callers: Vec<_> = (0..16)
            .map(|_| {
                let (cache, probes) = (cache.clone(), probes.clone());
                std::thread::spawn(move || {
                    cache.get_or_probe(&"K".to_string(), || {
                        probes.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(50));
                        7
                    })
                })
            })
            .collect();
        for caller in callers {
            assert_eq!(caller.join().unwrap(), 7);
        }
        assert_eq!(probes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_callers_share_one_probe() {
        let cache = Arc::new(Probed::<String, Option<String>>::new());
        let probes = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(2));
        let callers: Vec<_> = (0..2)
            .map(|_| {
                let (cache, probes, start) = (cache.clone(), probes.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    cache.get_or_probe(&"wsl".to_string(), || {
                        probes.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(150));
                        Some("/usr/bin".to_string())
                    })
                })
            })
            .collect();
        for caller in callers {
            assert_eq!(caller.join().unwrap().as_deref(), Some("/usr/bin"));
        }
        assert_eq!(probes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_probe_in_flight_when_forgotten_is_not_kept() {
        let cache = Arc::new(Probed::<String, Option<String>>::new());
        let started = Arc::new(Barrier::new(2));
        let forgotten = Arc::new(Barrier::new(2));
        let probe = {
            let (cache, started, forgotten) = (cache.clone(), started.clone(), forgotten.clone());
            std::thread::spawn(move || {
                cache.get_or_probe(&"wsl".to_string(), || {
                    started.wait();
                    forgotten.wait();
                    Some("stale".to_string())
                })
            })
        };
        started.wait();
        cache.forget();
        forgotten.wait();
        assert_eq!(probe.join().unwrap().as_deref(), Some("stale"));
        let fresh = cache.get_or_probe(&"wsl".to_string(), || Some("fresh".to_string()));
        assert_eq!(fresh.as_deref(), Some("fresh"));
    }

    /// Another machine's folder joins with `/` on every computer (a Windows
    /// app following a Linux machine asked for `/home/user/demo\README.md`);
    /// this computer's joins as its paths do.
    #[test]
    fn another_machines_folder_joins_with_slashes() {
        let (machine, _) = crate::features::git::tests::played_machine(false);
        let there = Folder::on(machine, "/home/user/demo");
        assert_eq!(
            there.join("README.md").to_string_lossy(),
            "/home/user/demo/README.md"
        );
        assert_eq!(
            there
                .at("/home/user/demo/docs")
                .join("guide.md")
                .to_string_lossy(),
            "/home/user/demo/docs/guide.md"
        );
        let here = std::env::temp_dir();
        assert_eq!(Folder::here(&here).join("a.txt"), here.join("a.txt"));
    }
}
