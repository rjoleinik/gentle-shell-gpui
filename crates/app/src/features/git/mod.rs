//! Git for the right rail, the sidebar's Changes and Branches tabs and the
//! Git pane. Runs `git`; call everything here off the UI thread.
//!
//! The output parsers and their models are `gentle_core::git`. Here, the
//! parent runs `git` and finds the top level; `snapshot` builds the right
//! rail's change list, `changes` reads and acts on the work tree for the
//! Changes tab, `refs` lists and acts on the Branches tab's refs, `log`
//! reads the commits for the Git pane, and `ops` runs the Git pane's actions.
//!
//! Each takes the repository as a [`Folder`]: one on this computer runs
//! `git` where its agents run ([`crate::features::backend::git`]); one on
//! another machine (a remote tab's) runs the same `git` there through that
//! machine's server (`exec`), with the same arguments and variables, so
//! the parsers read the same output. Paths git prints for it stay that
//! machine's paths.

use std::path::Path;
use std::process::Stdio;

pub use crate::features::backend::Folder;
use pi_rpc::remote::relay::{EXEC_MAX_TIMEOUT_MS, Exec, ExecOutput};

mod changes;
mod log;
pub mod ops;
mod refs;
mod snapshot;

pub use changes::{
    commit, discard, last_commit_message, push, stage, stage_tracked, staged_diff, stash_count,
    stash_push, unstage, unstage_all, work_tree,
};
pub use gentle_core::git::log::{Commit, Graph};
pub use gentle_core::git::refs::{RefEntry, RefsSnapshot, Worktree};
pub use gentle_core::git::status::{
    ChangeGroup, EntryKind, GitSnapshot, StatusEntry, WorkTree, change_groups,
};
pub use log::{History, Scope, earlier, history, history_mode};
pub use refs::{
    StashAction, add_worktree, checkout_remote, folder_contents, other_worktree_at, refs_snapshot,
    remove_worktree, stash, unlock_worktree,
};
pub use snapshot::snapshot;

/// A read: git's output when it succeeded. On another machine, not when
/// its output was cut: the parsers would take part of it for all of it.
fn git(cwd: &Folder, args: &[&str]) -> Option<String> {
    if cwd.is_remote() {
        let out = on_machine(cwd, &[], args, None).ok()?;
        return (out.code == Some(0) && !out.truncated).then_some(out.stdout);
    }
    let mut command = crate::features::backend::git(cwd, &[]);
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let out = command.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Why a read on another machine shows nothing ([`read`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// Its output came cut on the way (over the exec's output limit).
    Cut,
    /// The machine couldn't run it (not connected, the connection lost)
    /// or it ended with no exit code; why, in words.
    Machine(String),
}

/// [`git`] for a pane that says why a read on another machine failed:
/// git's output, `None` when git itself failed; on this computer exactly
/// as [`git`] reads it.
pub fn read(cwd: &Folder, args: &[&str]) -> Result<Option<String>, Unread> {
    if cwd.is_remote() {
        read_there(cwd, args, &[0])
    } else {
        Ok(git(cwd, args))
    }
}

/// The patch adding `path` (relative to `cwd`, a repository on another
/// machine) whole as a new file, as git prints it there (`git diff
/// --no-index` against the empty file): its content is that machine's,
/// never read from this computer's disk. `None` when git couldn't read it.
pub fn new_file_patch(cwd: &Folder, path: &str) -> Result<Option<String>, Unread> {
    let args = [
        "diff",
        "--no-index",
        "--no-color",
        "--no-ext-diff",
        "--",
        "/dev/null",
        path,
    ];
    // It exits 1 when the two differ, which a new file always does but an
    // empty one.
    read_there(cwd, &args, &[0, 1])
}

/// `args` read on the machine `cwd` is on: git's output when it exited
/// with one of `codes`, `None` with another.
fn read_there(cwd: &Folder, args: &[&str], codes: &[i32]) -> Result<Option<String>, Unread> {
    let out = on_machine(cwd, &[], args, None).map_err(Unread::Machine)?;
    if out.truncated {
        return Err(Unread::Cut);
    }
    match out.code {
        Some(code) => Ok(codes.contains(&code).then_some(out.stdout)),
        None => Err(Unread::Machine(UNFINISHED.to_string())),
    }
}

/// `args` for `git` in `cwd`, on the other machine it is on, with `env`
/// set, for at most `timeout_ms` (the exec default when `None`).
fn on_machine(
    cwd: &Folder,
    env: &[(&str, &str)],
    args: &[&str],
    timeout_ms: Option<u64>,
) -> Result<ExecOutput, String> {
    let machine = cwd.machine().ok_or("not on another machine")?;
    let exec = Exec {
        cwd: cwd.to_string_lossy().into_owned(),
        argv: std::iter::once("git")
            .chain(crate::features::backend::NO_DAEMON)
            .chain(args.iter().copied())
            .map(str::to_string)
            .collect(),
        env: env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
        timeout_ms,
    };
    machine.run(&exec)
}

/// A path `git` printed for the repository at `cwd`, as this app reads it:
/// on this computer, as [`crate::features::backend::host_path`] maps it;
/// on another machine, as printed, a path there.
fn printed_path(cwd: &Folder, printed: &str) -> Folder {
    if cwd.is_remote() {
        cwd.at(printed)
    } else {
        Folder::here(crate::features::backend::host_path(cwd, printed))
    }
}

/// `path` as git reads it for the repository at `cwd` (for `git worktree
/// add <folder>`): through [`crate::features::backend::there`] on this
/// computer, as it is on another machine.
fn there(cwd: &Folder, path: &Path) -> String {
    if cwd.is_remote() {
        path.to_string_lossy().into_owned()
    } else {
        crate::features::backend::there(cwd, path)
    }
}

/// The repository's top level for any path inside it.
pub fn toplevel(cwd: &Folder) -> Option<Folder> {
    let top = git(cwd, &["rev-parse", "--show-toplevel"])?;
    let top = top.trim();
    (!top.is_empty()).then(|| printed_path(cwd, top))
}

/// The last year's commit times (Unix seconds) on every ref, merges aside,
/// for the Git pane's activity strip.
pub fn activity(toplevel: &Folder) -> Vec<i64> {
    use gentle_core::git::activity::{LOG_ARGS, WEEKS, parse_times};
    // A week of slack: the grid starts on a Sunday up to a week before.
    let since = format!("--since={} days ago", WEEKS * 7 + 7);
    let mut args = LOG_ARGS.to_vec();
    args.push(&since);
    git(toplevel, &args)
        .map(|raw| parse_times(&raw))
        .unwrap_or_default()
}

/// A git setting as the repository sees it (`user.email`, `github.user`).
pub fn config(toplevel: &Folder, key: &str) -> Option<String> {
    git(toplevel, &["config", key])
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The shortened path of the repository when `root` is a folder inside a
/// larger one (its top level is above it); `None` when `root` is the top
/// level, or on another machine.
pub fn repository_path(root: &Folder, toplevel: &Folder) -> Option<String> {
    if root.is_remote() || toplevel.is_remote() {
        return None;
    }
    let root = std::fs::canonicalize(root.path()).unwrap_or_else(|_| root.to_path_buf());
    let home = dirs::home_dir();
    gentle_core::git::repo::nested_repository(
        &root.to_string_lossy(),
        &toplevel.to_string_lossy(),
        home.as_deref().map(|h| h.to_string_lossy()).as_deref(),
        cfg!(any(windows, target_os = "macos")),
    )
}

/// `path` for display, shortened with `~` under the home folder.
pub fn short_path(path: &Path) -> String {
    let home = dirs::home_dir();
    gentle_core::git::repo::shortened(
        &path.to_string_lossy(),
        home.as_deref().map(|h| h.to_string_lossy()).as_deref(),
        cfg!(any(windows, target_os = "macos")),
    )
}

/// Run `git` for its effect. The error is git's own message; credentials
/// are never prompted for (there is no terminal to answer). On another
/// machine it may take up to the longest an exec may run (a push, a
/// fetch); when it can't say how it ended, the error says why, and it is
/// never run again by itself: it may have run there. There, output cut on
/// the way is an error too: a caller would take part of it for all of it.
pub fn run(cwd: &Folder, args: &[&str]) -> Result<String, String> {
    if cwd.is_remote() {
        let out = on_machine(
            cwd,
            &[("GIT_TERMINAL_PROMPT", "0")],
            args,
            Some(EXEC_MAX_TIMEOUT_MS),
        )?;
        return match out.code {
            Some(0) if out.truncated => Err(CUT.to_string()),
            Some(0) => Ok(out.stdout),
            Some(_) => Err(failure(&out.stdout, &out.stderr)),
            // Out of time, or a signal: no exit code to tell.
            None => Err(match failure(&out.stdout, &out.stderr) {
                said if said.is_empty() => UNFINISHED.to_string(),
                said => format!("{UNFINISHED}: {said}"),
            }),
        };
    }
    let mut command = crate::features::backend::git(cwd, &[("GIT_TERMINAL_PROMPT", "0")]);
    command.args(args).stdin(Stdio::null());
    let out = command.output().map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(failure(
            &String::from_utf8_lossy(&out.stdout),
            &String::from_utf8_lossy(&out.stderr),
        ))
    }
}

/// Why an action on another machine failed when its output came cut.
const CUT: &str = "git finished on the machine, but its output was cut short, so it wasn't used; don't run it again";

/// Why an action on another machine failed when it ended with no exit code.
const UNFINISHED: &str = "git didn't finish on the machine (it ran out of time or was stopped)";

/// Why a git run failed: what it said on stderr, else on stdout.
fn failure(stdout: &str, stderr: &str) -> String {
    let message = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    message.trim().to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh repository under the temp folder, named after `test`, with one
    /// commit and three changes: `same.txt` rewritten with the same content
    /// and an older mtime (its index entry is stat-dirty, so a git command
    /// that refreshes the index rewrites `.git/index`), `edit.txt` edited
    /// (one line added, one replaced: 2 added, 1 removed) and `new.txt`
    /// untracked (one line). `None` without git.
    pub(crate) fn stat_dirty_repo(test: &str) -> Option<Folder> {
        pi_rpc::command("git").arg("--version").output().ok()?;
        let dir = Folder::here(std::env::temp_dir().join(format!(
            "gs-git-{test}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(dir.path()).unwrap();
        let sh = |args: &[&str]| run(&dir, args).unwrap();
        sh(&["init", "-q", "-b", "main"]);
        sh(&["config", "user.email", "t@example.com"]);
        sh(&["config", "user.name", "T"]);
        sh(&["config", "commit.gpgsign", "false"]);
        let same = dir.join("same.txt");
        std::fs::write(&same, "one\n").unwrap();
        std::fs::write(dir.join("edit.txt"), "a\nb\n").unwrap();
        sh(&["add", "same.txt", "edit.txt"]);
        sh(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("edit.txt"), "a\nc\nd\n").unwrap();
        std::fs::write(dir.join("new.txt"), "x\n").unwrap();
        std::fs::write(&same, "one\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&same)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        Some(dir)
    }

    /// What another machine's server was asked to run: each exec's folder,
    /// argv, variables and time.
    pub(crate) type Heard = std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>;

    /// Another machine, played over 127.0.0.1: its server runs each exec
    /// it is sent as `gentle-shell-server` would (the program directly, in
    /// the folder, with the variables) and answers how it ended, and lists
    /// and reads its files (`fs_list`, `fs_read`) as it would; what it
    /// was asked comes in `Heard`. `up: false` drops its end at once.
    pub(crate) fn played_machine(up: bool) -> (crate::features::remote::Runner, Heard) {
        play(up, None)
    }

    /// [`played_machine`] whose folder `there` (and every folder under it)
    /// is `here` on this computer: a path there isn't one here, so what it
    /// runs comes only through its execs.
    pub(crate) fn machine_at(
        there: &Path,
        here: &Path,
    ) -> (crate::features::remote::Runner, Heard) {
        play(true, Some((there.to_path_buf(), here.to_path_buf())))
    }

    /// [`machine_at`]'s connection, for a machine of the list to run over
    /// (`remote::run_over`).
    #[cfg(unix)]
    pub(crate) fn connection_at(there: &Path, here: &Path) -> (pi_rpc::remote::Connection, Heard) {
        played(true, Some((there.to_path_buf(), here.to_path_buf())))
    }

    fn play(
        up: bool,
        folder: Option<(PathBuf, PathBuf)>,
    ) -> (crate::features::remote::Runner, Heard) {
        let (ours, heard) = played(up, folder);
        (crate::features::remote::Runner::over("studio", ours), heard)
    }

    fn played(up: bool, folder: Option<(PathBuf, PathBuf)>) -> (pi_rpc::remote::Connection, Heard) {
        use pi_rpc::remote::relay::{self as wire, ExecOutput};
        use pi_rpc::remote::{Connection, Stream};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let ours = Connection::plain(Stream::Tcp(ours), "studio".into()).unwrap();
        let theirs = Connection::plain(Stream::Tcp(theirs), "app".into()).unwrap();
        let heard = Heard::default();
        if up {
            let heard = heard.clone();
            std::thread::spawn(move || {
                let incoming = theirs.incoming();
                // A path there, as it is here.
                let here = |there_path: &str| match &folder {
                    Some((there, here)) => {
                        here.join(Path::new(there_path).strip_prefix(there).unwrap())
                    }
                    None => PathBuf::from(there_path),
                };
                while let Ok(exec) = incoming.recv_blocking() {
                    heard.lock().unwrap().push(exec.clone());
                    let text = |v: &serde_json::Value| v.as_str().unwrap().to_string();
                    if let Some(answer) = files_answer(&exec, &here) {
                        theirs.send(&answer).unwrap();
                        continue;
                    }
                    let argv: Vec<String> =
                        exec["argv"].as_array().unwrap().iter().map(text).collect();
                    let mut command = std::process::Command::new(&argv[0]);
                    command
                        .args(&argv[1..])
                        .current_dir(here(&text(&exec["cwd"])))
                        .stdin(Stdio::null());
                    if let Some(env) = exec["env"].as_object() {
                        command.envs(env.iter().map(|(k, v)| (k, text(v))));
                    }
                    let id = text(&exec["id"]);
                    let answer = match command.output() {
                        Ok(out) => wire::exec_result(
                            &id,
                            &ExecOutput {
                                code: out.status.code(),
                                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                                truncated: false,
                            },
                        ),
                        Err(error) => wire::exec_error(&id, &error.to_string()),
                    };
                    theirs.send(&answer).unwrap();
                }
            });
        }
        (ours, heard)
    }

    /// A played machine's answer to `fs_list` or `fs_read`, as its server
    /// gives it, with `here` for where a path there is; `None` for any
    /// other message.
    fn files_answer(
        message: &serde_json::Value,
        here: &dyn Fn(&str) -> PathBuf,
    ) -> Option<serde_json::Value> {
        use pi_rpc::remote::relay::{self as wire, FsEntry, FsFile};
        use std::io::Read as _;
        let id = message["id"].as_str()?;
        let path = here(message["path"].as_str()?);
        let refused = |why: String| serde_json::json!({"type": "error", "id": id, "message": why});
        Some(match message["type"].as_str()? {
            "fs_list" => {
                let show = message["showIgnored"].as_bool().unwrap_or(false);
                let entries: Vec<FsEntry> = wire::listing::list_dir(&path, show)
                    .into_iter()
                    .map(|e| FsEntry {
                        name: e.name,
                        is_dir: e.is_dir,
                        hidden: e.hidden,
                        ignored: e.ignored,
                    })
                    .collect();
                wire::fs_list_result(id, &entries)
            }
            "fs_read" => match std::fs::File::open(&path) {
                Ok(file) => {
                    let meta = file.metadata().unwrap();
                    let mut data = Vec::new();
                    file.take(message["limit"].as_u64().unwrap())
                        .read_to_end(&mut data)
                        .unwrap();
                    let modified = meta.modified().unwrap();
                    wire::fs_read_result(
                        id,
                        &FsFile {
                            len: meta.len(),
                            modified: Some(
                                modified
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .unwrap()
                                    .as_millis() as u64,
                            ),
                            truncated: (data.len() as u64) < meta.len(),
                            data,
                        },
                    )
                }
                Err(error) => refused(format!("{}: {error}", path.display())),
            },
            _ => return None,
        })
    }

    /// A remote tab's repository: the same git runs on its machine, in its
    /// folder there, so the parsers read what they read here; its actions
    /// go there too, never prompting and with the longest exec time, and
    /// nothing of it is read from this computer's disk.
    #[test]
    fn a_repository_on_another_machine_runs_the_same_git_there() {
        let Some(dir) = stat_dirty_repo("remote") else {
            return;
        };
        let (machine, heard) = played_machine(true);
        let there = Folder::on(machine, dir.path());

        assert_eq!(work_tree(&there), work_tree(&dir));
        assert_eq!(refs_snapshot(&there), refs_snapshot(&dir));
        let top = toplevel(&there).unwrap();
        assert_eq!(top.machine(), there.machine(), "a path there stays there");
        assert_eq!(top.path(), toplevel(&dir).unwrap().path());
        // An untracked file's lines are counted from this computer's disk
        // only for a repository here.
        let untracked = |folder: &Folder| {
            let snapshot = snapshot(folder).unwrap();
            let new = snapshot.files.iter().find(|f| f.path == "new.txt").unwrap();
            (new.status, new.added)
        };
        assert_eq!(untracked(&dir), ('?', Some(1)));
        assert_eq!(untracked(&there), ('?', None));

        heard.lock().unwrap().clear();
        stage(&there, &["new.txt".into()]).unwrap();
        let staged = work_tree(&dir).unwrap();
        let new = staged.entries.iter().find(|e| e.path == "new.txt").unwrap();
        assert_eq!(new.staged(), Some('A'), "staged on the machine");
        let cwd = dir.to_string_lossy().into_owned();
        let asked = |heard: &Heard| {
            let mut exec = heard.lock().unwrap()[0].clone();
            exec.as_object_mut().unwrap().remove("id");
            exec
        };
        assert_eq!(
            asked(&heard),
            serde_json::json!({"type": "exec", "cwd": cwd,
                "argv": ["git", "-c", "core.fsmonitor=false", "--literal-pathspecs", "add", "-A", "--", "new.txt"],
                "env": {"GIT_TERMINAL_PROMPT": "0"}, "timeoutMs": 600_000})
        );
        // A read asks with nothing added and the exec's own time.
        heard.lock().unwrap().clear();
        stash_count(&there);
        assert_eq!(
            asked(&heard),
            serde_json::json!({"type": "exec", "cwd": cwd,
                "argv": ["git", "-c", "core.fsmonitor=false", "--no-optional-locks", "stash", "list", "--format=%gd"]})
        );
        // git's own refusal, as it says it here.
        assert_eq!(
            run(&there, &["switch", "no-such-branch"]),
            run(&dir, &["switch", "no-such-branch"])
        );
        let _ = std::fs::remove_dir_all(dir.path());
    }

    /// A merge, rebase or cherry-pick stopped midway on another machine is
    /// found as it is here, asking that machine's git only (no other
    /// program, which a Windows server may not have).
    #[test]
    fn a_command_stopped_midway_on_another_machine_is_found_with_git_alone() {
        use gentle_core::git::ops::InProgress;
        if pi_rpc::command("git").arg("--version").output().is_err() {
            return;
        }
        let dir = Folder::here(std::env::temp_dir().join(format!(
            "gs-git-midway-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(dir.path()).unwrap();
        let sh = |args: &[&str]| run(&dir, args);
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "T"],
            &["config", "commit.gpgsign", "false"],
        ] {
            sh(args).unwrap();
        }
        let commit = |text: &str| {
            std::fs::write(dir.join("a.txt"), text).unwrap();
            sh(&["commit", "-q", "-am", text]).unwrap();
        };
        std::fs::write(dir.join("a.txt"), "base\n").unwrap();
        sh(&["add", "a.txt"]).unwrap();
        sh(&["commit", "-q", "-m", "base"]).unwrap();
        sh(&["branch", "side"]).unwrap();
        commit("main\n");
        sh(&["switch", "-q", "side"]).unwrap();
        commit("side\n");
        let side = sh(&["rev-parse", "HEAD"]).unwrap().trim().to_string();
        sh(&["switch", "-q", "main"]).unwrap();
        let (machine, heard) = played_machine(true);
        let there = Folder::on(machine, dir.path());
        let found = |what: Option<InProgress>| {
            assert_eq!(log::in_progress(&dir), what, "here");
            assert_eq!(log::in_progress(&there), what, "there");
        };

        found(None);
        assert!(sh(&["cherry-pick", &side]).is_err());
        found(Some(InProgress::CherryPick));
        sh(&["cherry-pick", "--abort"]).unwrap();
        assert!(sh(&["merge", "side"]).is_err());
        found(Some(InProgress::Merge));
        sh(&["merge", "--abort"]).unwrap();
        assert!(sh(&["rebase", "side"]).is_err());
        found(Some(InProgress::Rebase));
        sh(&["rebase", "--abort"]).unwrap();
        found(None);

        let programs: Vec<serde_json::Value> = heard
            .lock()
            .unwrap()
            .iter()
            .map(|exec| exec["argv"][0].clone())
            .collect();
        assert!(!programs.is_empty());
        assert!(
            programs.iter().all(|program| program == "git"),
            "{programs:?}"
        );
        let _ = std::fs::remove_dir_all(dir.path());
    }

    /// Another machine whose server answers every exec with `output`.
    pub(crate) fn answering(output: ExecOutput) -> crate::features::remote::Runner {
        use pi_rpc::remote::relay as wire;
        use pi_rpc::remote::{Connection, Stream};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let ours = Connection::plain(Stream::Tcp(ours), "studio".into()).unwrap();
        let theirs = Connection::plain(Stream::Tcp(theirs), "app".into()).unwrap();
        std::thread::spawn(move || {
            let incoming = theirs.incoming();
            while let Ok(exec) = incoming.recv_blocking() {
                let id = exec["id"].as_str().unwrap();
                theirs.send(&wire::exec_result(id, &output)).unwrap();
            }
        });
        crate::features::remote::Runner::over("studio", ours)
    }

    /// An action on another machine succeeds only with all git printed:
    /// output cut on the way is an error saying so, never taken for all of
    /// it, and a run that ended with no exit code (out of time, or stopped)
    /// says so in plain words, with what git said when it said anything.
    #[test]
    fn an_action_on_another_machine_fails_with_cut_output_or_no_exit_code() {
        let cut = answering(ExecOutput {
            code: Some(0),
            stdout: "diff --git a/a.txt b/a.txt\n+one\n".into(),
            stderr: String::new(),
            truncated: true,
        });
        let there = Folder::on(cut, "/work");
        let said = "git finished on the machine, but its output was cut short, so it wasn't used; don't run it again";
        assert_eq!(staged_diff(&there, 10_000), Err(said.to_string()));
        assert_eq!(run(&there, &["status"]), Err(said.to_string()));

        let stopped = |stderr: &str| {
            let machine = answering(ExecOutput {
                code: None,
                stdout: String::new(),
                stderr: stderr.into(),
                truncated: false,
            });
            run(&Folder::on(machine, "/work"), &["push"])
        };
        let unfinished = "git didn't finish on the machine (it ran out of time or was stopped)";
        assert_eq!(stopped(""), Err(unfinished.to_string()));
        assert_eq!(
            stopped("Counting objects: 3\n"),
            Err(format!("{unfinished}: Counting objects: 3"))
        );

        // All of it, with its exit code: as before.
        let whole = answering(ExecOutput {
            code: Some(0),
            stdout: "ok\n".into(),
            stderr: String::new(),
            truncated: false,
        });
        assert_eq!(
            run(&Folder::on(whole, "/work"), &["status"]),
            Ok("ok\n".into())
        );
    }

    /// A machine whose connection is gone runs nothing, and nothing runs
    /// here in its stead: the action fails saying why, a read finds nothing.
    #[test]
    fn git_for_a_machine_that_is_gone_runs_nowhere() {
        let here = std::env::temp_dir().join(format!("gs-git-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&here);
        let (machine, _) = played_machine(false);
        let there = Folder::on(machine, &here);
        let started = std::time::Instant::now();
        let refused = run(&there, &["init", "-q"]).unwrap_err();
        assert!(
            refused.starts_with("studio: the connection to the machine was lost")
                || refused.starts_with("studio: could not send the command"),
            "{refused}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(toplevel(&there), None);
        assert!(!here.exists(), "git ran on this computer");
    }

    /// A repository here: git runs on this computer as it always did, with
    /// nothing of another machine's in it, and untracked lines read from
    /// disk.
    #[test]
    fn a_repository_here_runs_git_on_this_computer() {
        let Some(dir) = stat_dirty_repo("here") else {
            return;
        };
        let top = toplevel(&dir).unwrap();
        assert!(!top.is_remote());
        assert_eq!(
            top.path(),
            crate::features::backend::host_path(
                &dir,
                run(&dir, &["rev-parse", "--show-toplevel"]).unwrap().trim()
            )
        );
        stage(&dir, &["new.txt".into()]).unwrap();
        let new = work_tree(&dir)
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.path == "new.txt");
        assert_eq!(new.unwrap().staged(), Some('A'));
        let _ = std::fs::remove_dir_all(dir.path());
    }

    /// The real git commands against a throwaway repository.
    #[test]
    fn smoke_against_temp_repo() {
        if pi_rpc::command("git").arg("--version").output().is_err() {
            return;
        }
        let dir = Folder::here(std::env::temp_dir().join(format!(
            "gentle-git-smoke-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(dir.path()).unwrap();
        let sh = |args: &[&str]| run(&dir, args).unwrap();
        sh(&["init", "-q", "-b", "main"]);
        sh(&["config", "user.email", "t@example.com"]);
        sh(&["config", "user.name", "T"]);
        sh(&["config", "commit.gpgsign", "false"]);
        let top = toplevel(&dir).unwrap();

        // Before the first commit: no HEAD, nothing to unstage against.
        std::fs::write(dir.join("a file.txt"), "one\n").unwrap();
        let tree = work_tree(&top).unwrap();
        assert_eq!(tree.branch.head.as_deref(), Some("main"));
        assert_eq!(tree.branch.oid, None);
        assert_eq!(tree.entries[0].unstaged(), Some('?'));
        stage(&top, &["a file.txt".into()]).unwrap();
        assert_eq!(work_tree(&top).unwrap().entries[0].staged(), Some('A'));
        unstage_all(&top).unwrap();
        assert_eq!(work_tree(&top).unwrap().entries[0].unstaged(), Some('?'));
        stage(&top, &["a file.txt".into()]).unwrap();
        assert!(commit(&top, "", "", false).is_err());
        commit(&top, "feat: first", "Body line.", false).unwrap();
        assert_eq!(
            last_commit_message(&top),
            Some(("feat: first".into(), "Body line.".into()))
        );

        // The Unstaged group's "Stage all": tracked edits only, new files stay.
        std::fs::write(dir.join("a file.txt"), "edit\n").unwrap();
        std::fs::write(dir.join("loose.txt"), "x\n").unwrap();
        stage_tracked(&top).unwrap();
        let sides: Vec<_> = work_tree(&top)
            .unwrap()
            .entries
            .iter()
            .map(|e| (e.path.clone(), e.staged(), e.unstaged()))
            .collect();
        assert_eq!(
            sides,
            vec![
                ("a file.txt".to_string(), Some('M'), None),
                ("loose.txt".to_string(), None, Some('?')),
            ]
        );
        unstage_all(&top).unwrap();
        discard(&top, &work_tree(&top).unwrap().entries[0], false).unwrap();
        std::fs::remove_file(dir.join("loose.txt")).unwrap();
        assert!(work_tree(&top).unwrap().entries.is_empty());

        // Staged and unstaged halves of one file, then a rename.
        std::fs::write(dir.join("a file.txt"), "two\n").unwrap();
        stage(&top, &["a file.txt".into()]).unwrap();
        std::fs::write(dir.join("a file.txt"), "three\n").unwrap();
        let entry = work_tree(&top).unwrap().entries.remove(0);
        assert_eq!((entry.staged(), entry.unstaged()), (Some('M'), Some('M')));
        assert!(staged_diff(&top, 10_000).unwrap().contains("+two"));
        discard(&top, &entry, false).unwrap();
        let entry = work_tree(&top).unwrap().entries.remove(0);
        assert_eq!((entry.staged(), entry.unstaged()), (Some('M'), None));
        unstage(&top, &["a file.txt".into()]).unwrap();
        discard(&top, &work_tree(&top).unwrap().entries[0], false).unwrap();
        assert!(work_tree(&top).unwrap().entries.is_empty());
        sh(&["mv", "a file.txt", "b file.txt"]);
        let entry = work_tree(&top).unwrap().entries.remove(0);
        assert_eq!(entry.staged(), Some('R'));
        assert_eq!(entry.orig.as_deref(), Some("a file.txt"));
        discard(&top, &entry, true).unwrap();
        assert!(work_tree(&top).unwrap().entries.is_empty());
        commit(&top, "", "", true).unwrap();

        // Stash, refs and the footer numbers.
        std::fs::write(dir.join("new.txt"), "x\n").unwrap();
        stash_push(&top, "parked").unwrap();
        sh(&["branch", "feature/x"]);
        sh(&["tag", "v0.1"]);
        let refs = refs_snapshot(&top).unwrap();
        assert_eq!(refs.head.branch.as_deref(), Some("main"));
        assert_eq!(refs.head.upstream, None);
        assert_eq!(refs.head.commits, 1);
        assert!(!refs.head.dirty);
        assert_eq!(refs.branches.len(), 2);
        assert!(refs.branches.iter().any(|b| b.current && b.name == "main"));
        assert_eq!(refs.tags[0].name, "v0.1");
        assert_eq!(refs.stashes[0].message, "parked");
        assert!(refs.worktrees.is_empty());
        stash(&top, StashAction::Pop, &refs.stashes[0].name).unwrap();
        assert_eq!(work_tree(&top).unwrap().entries[0].path, "new.txt");
        assert!(push(&top).unwrap_err().contains("no remote"));
        stash_push(&top, "parked again").unwrap();

        // Worktrees: beside the repository, even when made from a linked one.
        let feature = add_worktree(&top, "feature/x", false).unwrap();
        let siblings = top.with_file_name(format!(
            "{}.worktrees",
            top.file_name().unwrap().to_string_lossy()
        ));
        assert_eq!(feature, siblings.join("feature-x"));
        let fix = add_worktree(&top.at(&feature), "fix", true).unwrap();
        assert_eq!(fix, siblings.join("fix"));
        let refs = refs_snapshot(&top).unwrap();
        let listed = |refs: &RefsSnapshot| -> Vec<PathBuf> {
            let mut paths: Vec<PathBuf> = refs.worktrees.iter().map(|w| w.path.clone()).collect();
            paths.sort();
            paths
        };
        assert_eq!(listed(&refs), vec![feature.clone(), fix.clone()]);
        assert!(refs.worktrees.iter().all(|w| !w.main && !w.missing));
        assert!(refs.branches.iter().any(|b| b.name == "fix"));
        // From a linked worktree: the main one and the other linked one,
        // not itself; the main one's branch is checked out elsewhere.
        let linked = toplevel(&top.at(&feature)).unwrap();
        assert_eq!(linked.path(), feature.as_path());
        let from_linked = refs_snapshot(&linked).unwrap();
        assert_eq!(listed(&from_linked), vec![top.to_path_buf(), fix.clone()]);
        let main = from_linked.worktrees.iter().find(|w| w.main).unwrap();
        assert_eq!(
            (main.path.as_path(), main.branch.as_deref()),
            (top.path(), Some("main"))
        );
        // A tab working in a worktree, or below it, other than the shown
        // one's; its own worktree and folders outside the repository are not.
        assert_eq!(
            other_worktree_at(&top, &feature.join("src")),
            Some(feature.clone())
        );
        assert_eq!(other_worktree_at(&top, &dir), None);
        assert_eq!(other_worktree_at(&top, &siblings), None);
        assert_eq!(other_worktree_at(&linked, &top), Some(top.to_path_buf()));
        assert_eq!(other_worktree_at(&linked, &feature), None);
        // Gentle Shell's review candidate views stay out, from either side.
        let view = gentle_core::git::refs::candidate_views(&top.join(".git")).join("0b1c");
        let view_arg = view.to_string_lossy().into_owned();
        sh(&["worktree", "add", "--detach", "--no-checkout", &view_arg]);
        assert_eq!(listed(&refs_snapshot(&top).unwrap()).len(), 2);
        assert_eq!(listed(&refs_snapshot(&linked).unwrap()).len(), 2);
        sh(&["worktree", "remove", "--force", &view_arg]);
        // A branch checked out elsewhere can't get a second worktree.
        assert!(add_worktree(&top, "fix", false).is_err());
        // Modified or untracked files keep a worktree, said without git's
        // `use --force`; ignored files go with it, its branch stays.
        std::fs::write(top.join(".git/info/exclude"), "*.log\n").unwrap();
        std::fs::write(fix.join("wip.txt"), "x\n").unwrap();
        std::fs::write(fix.join("debug.log"), "x\n").unwrap();
        let contents = folder_contents(&top.at(&fix)).unwrap();
        assert_eq!(
            (
                contents.modified,
                contents.untracked,
                contents.ignored.clone()
            ),
            (0, 1, vec!["debug.log".to_string()])
        );
        assert_eq!(remove_worktree(&top, &fix).unwrap_err(), contents.refusal());
        std::fs::remove_file(fix.join("wip.txt")).unwrap();
        assert!(!folder_contents(&top.at(&fix)).unwrap().blocks_removal());
        remove_worktree(&top, &fix).unwrap();
        assert!(!fix.exists());
        assert!(
            refs_snapshot(&top)
                .unwrap()
                .branches
                .iter()
                .any(|b| b.name == "fix")
        );
        // Folders deleted by hand: each is forgotten on its own, and a
        // locked one (never prunable) is missing until unlocked and forgotten.
        let gone = add_worktree(&top, "gone", true).unwrap();
        let usb = add_worktree(&top, "usb", true).unwrap();
        sh(&[
            "worktree",
            "lock",
            "--reason",
            "usb drive",
            &usb.to_string_lossy(),
        ]);
        for folder in [&feature, &gone, &usb] {
            std::fs::remove_dir_all(folder).unwrap();
        }
        let refs = refs_snapshot(&top).unwrap();
        let tree = |path: &Path| refs.worktrees.iter().find(|w| w.path == path).unwrap();
        assert!(tree(&feature).prunable && tree(&feature).missing);
        assert!(tree(&gone).prunable && tree(&gone).missing);
        let locked = tree(&usb);
        assert!(locked.missing && !locked.prunable);
        assert_eq!(locked.locked.as_deref(), Some("usb drive"));
        remove_worktree(&top, &gone).unwrap();
        assert_eq!(
            listed(&refs_snapshot(&top).unwrap()),
            vec![feature.clone(), usb.clone()]
        );
        assert!(remove_worktree(&top, &usb).is_err());
        unlock_worktree(&top, &usb).unwrap();
        let refs = refs_snapshot(&top).unwrap();
        let unlocked = refs.worktrees.iter().find(|w| w.path == usb).unwrap();
        assert!(unlocked.locked.is_none() && unlocked.missing);
        remove_worktree(&top, &usb).unwrap();
        remove_worktree(&top, &feature).unwrap();
        assert!(refs_snapshot(&top).unwrap().worktrees.is_empty());

        let _ = std::fs::remove_dir_all(&siblings);
        let _ = std::fs::remove_dir_all(dir.path());
    }
}
