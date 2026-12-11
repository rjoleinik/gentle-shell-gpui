# Development

How to build, run, test and release Gentle Shell GPUI, and how to work on the project day to day without touching the developer's real app or data. Boundaries and code rules live in [`architecture.md`](architecture.md) and in the [ADRs](adr/); this page only links to them.

## Requirements

| Requirement | Details |
| --- | --- |
| Rust | Stable, 1.88 or newer ([install](install.md#requirements)). The workspace uses `edition = "2024"` and the code uses `if let … && …` (let chains). There is no `rust-toolchain` or `rust-version`: CI installs `dtolnay/rust-toolchain@stable`. |
| Components | `clippy` (CI installs it explicitly) and `rustfmt`. |
| Gentle Shell | Needed for agent tabs: `npm install -g gentle-pi --allow-scripts=gentle-pi` and `gentle-shell setup`, or the standalone install in `~/.gentle-shell/bin/gentle-shell`. Without it the app still opens and shows the setup screen. |
| Node.js | On the PATH (or the one the app installs in `<data dir>/gentle-shell-gpui/toolchain`). |
| Linux | GPUI, WebKitGTK and GStreamer libraries, the same ones CI installs (`.github/workflows/ci.yml`). |
| macOS (packaging) | `codesign`, `ditto`, `hdiutil`, `plutil` (ship with the system/Xcode CLT). Regenerating icons: `python3`, `swift`, `iconutil`. |
| Windows (installer) | Inno Setup 6 (`ISCC.exe`). |

Linux packages (Debian/Ubuntu), copied from CI:

```bash
sudo apt-get install -y libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libvulkan-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev \
  libwebkit2gtk-4.1-dev libgtk-3-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
```

## Workspace

Root `Cargo.toml`: `resolver = "2"`, members `crates/core`, `crates/pi-rpc`, `crates/app`. Version, edition and license live in `[workspace.package]` and the crates inherit them (`version.workspace = true`). Shared dependencies (`anyhow`, `async-channel`, `regex`, `serde`, `serde_json`) are declared in `[workspace.dependencies]`.

| Crate | Package | What it is |
| --- | --- | --- |
| `crates/app` | `gentle-shell-gpui` (binary, `src/main.rs`) | The GPUI app. `build.rs` embeds the icon and version in the Windows `.exe`; on other OSes it does nothing. |
| `crates/core` | `gentle-core` (lib `gentle_core`) | Pure logic. Depends only on `regex`, `serde`, `serde_json`. |
| `crates/pi-rpc` | `pi-rpc` | Launcher resolution, homes, JSONL client, login (`login-helper.mjs`). No GPUI. |

Profiles (`Cargo.toml`):

| Profile | Use |
| --- | --- |
| `dev` | `debug = "line-tables-only"`; dependencies (`[profile.dev.package."*"]`) use `opt-level = 2`, so a `cargo run` without `--release` is usable. |
| `release` | Cargo default: fast to build, for local testing. |
| `dist` | Inherits `release` with `lto = "thin"`, `codegen-units = 1`, `strip = true`. Used by the `packaging/` scripts and the workflows. Binary is ~1/3 smaller, build is much slower. |

## Build and run

```bash
cargo run                         # dev
cargo run --release -- .          # optimized, opens the current folder
cargo build --profile dist -p gentle-shell-gpui   # as in a release
```

### CLI

`crates/app/src/cli.rs`: `gentle-shell-gpui [FOLDER] [--cwd] [-p|--prompt TEXT]`.

| Argument | Effect |
| --- | --- |
| `FOLDER` | Selects (or creates) the workspace with that root. Ignored if it is not a directory. Without a folder, the last workspace is restored; with none saved, none is created and the folder explorer opens (on the launch folder, `cli::default_cwd`) to choose the first one. Closing it leaves the window empty, with **Open folder** to reopen it. |
| `--cwd` | Without `FOLDER`, opens the folder the app was launched in (`cli::launch_dir`) as a workspace instead of restoring the last one. It is what `gsd` passes; a plain launch (Start menu, Finder, Dock) never uses its launch folder this way. A `FOLDER` that doesn't exist is ignored without falling back to the launch folder. |
| `--tab t`, `--tab a` (hidden) | Used by `gsd t` and `gsd a` to open one terminal or agent tab in the caller’s current folder. A positional `t` or `a` passed directly to the app still means a folder. |
| `-p TEXT`, `--prompt TEXT` | Opens a new agent tab and, once the backend starts, runs the text as if it had been typed in the composer (`SessionView::run_text` in `features/session/submit.rs`). |
| `-p "!cmd"` | Runs `cmd` as a shell command in that tab; `-p "!!cmd"` keeps it out of the context (Pi convention). |
| `--diagnostics` | Records resource diagnostics for this run, like `GENTLE_SHELL_GPUI_DIAGNOSTICS=1` (see [Diagnostics](#diagnostics)). |
| `--diagnostics-report [FILE]` | Prints the ranking of a recording (the newest one without `FILE`) and exits. |

`-p` is useful during development to bring the app to a specific state without typing into it.

`gsd` (`crates/app/src/platform/gsd.rs`) is the user's command for this: a generated shim that runs `<app> --cwd "$@"` in the background (`start "" "<app>" --cwd %*` in a `.cmd` on Windows) and returns to the prompt for folder launches. `gsd workspace …` runs synchronously. So do `gsd t` and `gsd a`: they start Desktop if needed, reuse the workspace rooted at the caller’s folder (or create one with only the requested tab), and return the result to the shell. These two forms take no other arguments. Use `gsd ./t` or `gsd ./a` for a folder with either name. Local GPUI terminal tabs and the floating terminal have a fallback shim in `<app data dir>/terminal/bin` (`gsd.cmd` on Windows). Startup writes it even in an isolated copy, under that copy’s data dir. Only local PTYs append the folder to their inherited PATH. On Unix, if a shell profile later appends another directory, the fallback checks the shell’s current PATH: it runs the first other executable `gsd` unless that is another Desktop shim. Windows uses ordinary PATH order without this forwarding. For external shells, installation is opt-in: the Windows installer ships `{app}\bin\gsd.cmd` and adds `{app}\bin` to `HKCU\Environment\Path` (removed on uninstall); ⌘K → Install `gsd` command writes `~/.local/bin/gsd` (macOS, Linux) or `<app data dir>\bin\gsd.cmd` plus that folder on the user PATH (Windows, read and written as the raw `REG_EXPAND_SZ` value so `%VAR%` entries survive). A marker line makes a `gsd` file the app's own: startup refreshes only that one (the executable moves on update), and the install refuses to overwrite anyone else's. An isolated copy (`GENTLE_SHELL_GPUI_DATA_DIR`) never refreshes it.

### Single instance

`crates/app/src/platform/instance.rs`: one app per user, whatever the build. The primary instance listens on a loopback TCP port and registers it with a random token in `<data dir>/gentle-shell-gpui/instance.json` (mode 0600 on Unix). A second launch sends its `OpenRequest { folder, prompt }` to the primary and exits (`Role::Forwarded`); if there is no live listener, it becomes the primary. The commands agents run (`gentle-browser`, `gentle-device`, `gentle-open`, `workspace`) look for the app in `GENTLE_SHELL_GPUI_INSTANCE`, the record of the app that started the agent, before their own data folder, since an agent home may move it (Windows' `%APPDATA%`); `GENTLE_SHELL_GPUI_DATA_DIR`, when set, still wins.

Practical consequence: with your installed app open, `cargo run` **does not open a new window**; it sends the folder and prompt to the app that is already running. To run a development build at the same time, change the data dir (see [Isolated testing](#isolated-testing)).

### Data dir

Everything the app stores lives under `dirs::data_dir()/gentle-shell-gpui/`, or under `GENTLE_SHELL_GPUI_DATA_DIR` when it is set (`shared/data_dir.rs`, see [Isolated testing](#isolated-testing)):

| File | Owner |
| --- | --- |
| `instance.json` | `platform/instance.rs` |
| `workspaces.json` | `features/workspaces/store.rs` |
| `settings.json` | `shared/themes.rs` (`store_path`): theme, the Appearance sliders (`transparency`, `blur`, `opacity`: 0–1 each, two decimals; a missing key takes its default — 0.6 (0.15 on Linux), 0 and 0 — so a file from before Blur and Opacity keeps its transparency; `read_glass`, `write_glass`), the interface size (`interfaceScale`, a factor such as `1.25`), the fonts (`interfaceFont`, `codeFont`, `terminalFont`: a family name; absent means the default, and the terminal follows the code font), the code and terminal sizes (`codeFontSize`, `terminalFontSize`: px at 100 % zoom, 8–32; absent means the default 13; the interface has no size of its own, Interface size sets it), the composer's kisses while typing (`composerParticles`: `"auto"`, which follows the system's reduce motion, or `"off"`; anything else reads as auto, written by `shared/kisses.rs`), whether themes draw their decorations (`themeDecorations`: `"shown"` or `"hidden"`; anything else reads as shown, written by `shared/backdrop/mod.rs`), whether scenes and Agent UI motion keep running while the window is behind (`animateWhenUnfocused`: `true` turns it on; absent or anything else is off, written by `shared/backdrop/mod.rs`), whether scenes keep moving while the person types or the shown agent works (`animateWhileWorking`: `false` turns it off; absent or anything else is on, written by `shared/backdrop/mod.rs`), the panel edges (`panelBorders`: `"off"`, `"theme"`, `"neutral"` or `"custom"`, anything else reads as neutral; `panelBorderColor`: the custom color, `"#rrggbb"`; both written by `shared/panel_borders.rs`), the task list (`todoStyle`: `"island"`, `"chip"`, `"line"`, `"panel"`, `"card"`, `"corner"`, `"drawer"` or `"board"`, anything else reads as island; `todoCorner`: `"top-left"`, `"top-right"`, `"bottom-left"` or `"bottom-right"` (the default); `todoTabProgress` and `todoToasts`: `true` turns each on; all written by `features/session/todo_style.rs`), whether the conversation shows the model's thinking (`hideThinking`: `true` hides it; written by `features/session/thinking_view.rs`), the water reminder (`hydration`: `{ "enabled": true, "everyMinutes": 60 }`, written by `features/hydration`), remote access (`remoteHost`: `{ "enabled": false, "address": "0.0.0.0", "port": 47470, "reachAddress": "<host name>" }`, written by `features/remote`; see `docs/integrations.md`), Agent UI (`genuiMode`: `"proactive"`, `"asked"` or `"off"`, written by `features/genui/mode.rs`), where agents run (`backend`, written by `features/backend/`; see `docs/integrations.md`) and the `onboarding` key (`{ "done": true, "version": … }`) that decides the first run (`features/setup/mod.rs`: `first_run`, `mark_done`). |
| `app-update.json` | `features/app_update/cache.rs` |
| `login-path.json` | `pi-rpc/src/launch.rs` (`set_login_path_file`, set in `main.rs`): the last login PATH read (`path`) and the shell it came from (`source`: `$SHELL`, or `registry` on Windows). A later launch starts its first agent on it while the login shell runs again in the background; a program not found on it before that read answers (`gentle-shell`, `node` or another installed since the last launch) makes the lookup read the login shell then and look once more. Deleting it makes the next launch wait for the login shell once. |
| `toolchain/` | `features/setup/mod.rs` (Node, npm prefix, Engram, Maestro and its Java, and the diagram renderer `bin/merman-cli`, installed by the app) |
| `diagnostics/` | `features/diagnostics/`: resource recordings (`diagnostics-<UTC>.jsonl`), only when diagnostics are on; the newest 10 are kept. |
| `remote/` | `features/remote/` through `pi_rpc::remote`: this computer's key as a device of the machines it pairs with (`identity.key`), created when the first machine is added, and those machines (`machines.json`). The pairing host's key and paired devices are the server's (`<server state>/host/`). |
| `crash.log`, `crash.old.log` | `features/diagnostics/crash.rs`: every panic, always on (see [Crash log](#crash-log)). Past 512 KB the log becomes `crash.old.log`, replacing the previous one. |
| `avatars/` | `features/history/avatars.rs`: commit authors' pictures for the Git pane, 64 px PNGs named by the SHA-256 of the address; an empty `<hash>.none` marks an address without one for a week. Deleting the folder makes the pane look them up again. |

`dirs::data_dir()` is `~/Library/Application Support` on macOS, `$XDG_DATA_HOME` or `~/.local/share` on Linux and `%APPDATA%` on Windows. On macOS and Linux it is derived from `HOME`.

### Environment variables

| Variable | Where it is read | Effect |
| --- | --- | --- |
| `GENTLE_SHELL_BIN` | `pi-rpc/src/launch.rs` (`resolve_backend`), `home.rs` | Launcher to use. Normal order: `GENTLE_SHELL_BIN`, standalone install (`bundled_launcher`: `~/.gentle-shell/bin/gentle-shell`; on Windows `%LOCALAPPDATA%\gentle-shell\bin\gentle-shell.cmd`, `%USERPROFILE%\.gentle-shell-bundle\bin\gentle-shell.cmd`, then gentle-ai's managed `%LOCALAPPDATA%\gentle-shell\install\bin\gentle-shell.cmd`), `gentle-shell` on the combined PATH. If set, the config home is not derived from the standalone launcher. Pointing it at the managed install's binding or its WindowsApps shim still starts that install's Node. |
| `GENTLE_SHELL_ARGS` | `launch.rs` (`extra_args`, `split_args`), `home.rs` | Options before `--mode rpc`, separated by spaces; `"…"` or `'…'` keep a path with spaces in one argument, and backslashes stay literal: `--link`, `--isolated`, `--home "<dir>"`. They also decide which home the app uses for `auth.json` and config. |
| `GENTLE_SHELL_HOME` | `home.rs` | Isolated home (default `~/.gentle-shell/agent`). |
| `GENTLE_SHELL_USER_PI_HOME`, `PI_CODING_AGENT_DIR` | `home.rs` | Pi home for `--link` (default `~/.pi/agent`). |
| `GENTLE_PI_CONFIG_HOME` | `home.rs` (`config_home`) | Wins over any other Gentle Shell config folder. |
| `GENTLE_SHELL_CONFIG` | `pi-rpc/src/home.rs` (`launcher_config_path`), used by `resolve_homes`, `features/updates/` and `features/setup/gentle.rs` | Path to the launcher's `config.json` when set and non-empty, like the launcher's `resolveConfigPath` (default `~/.gentle-shell/config.json`). gentle-ai's managed install replaces it with its `config\gentle-shell.json`. |
| `GENTLE_PI_BACKGROUND_SUBAGENTS` | `features/settings/snapshot.rs` | Source of the background subagents policy shown in Settings. |
| `GENTLE_SHELL_GENTLE_AI_PIN` | `features/setup/gentle.rs` | Gentle AI pin used by the setup check. |
| `ENGRAM_URL`, `ENGRAM_PORT`, `ENGRAM_HTTP_TOKEN` | `features/memory/client.rs` | Engram server (default port `7437`). |
| `ENGRAM_BIN` | `features/setup/extras.rs` | Engram binary for the check, ahead of the PATH. Resolved the way it is run (a bare name on the PATH counts); when nothing it names can be run the check fails with that path and Install and Update stop, since a download can't fix it. Only for Engram on this computer: in a backend, Setup looks for Engram there. |
| `SHELL` | `launch.rs` (`login_source`, `login_shell_path`), `features/terminal/mod.rs` | Login shell whose PATH is combined (Unix), and the shell for terminal panels. A login PATH saved by another shell is not used. |
| `GOBIN`, `GOPATH` | `launch.rs` (`go_bin_dir`) | Where `go install` puts programs (default `~/go/bin`), added at the end of the combined PATH when it exists. |
| `GENTLE_SHELL_GPUI_DATA_DIR` | `shared/data_dir.rs` | Replaces the app's data folder (`<data dir>/gentle-shell-gpui`). Gentle Shell's homes still come from `HOME`. |
| `GENTLE_SHELL_GPUI_INSTANCE` | `platform/instance.rs` (`AGENT_ENV`) | Set by the app for every agent on this computer (`features/backend/mod.rs`, `launch_spec`): its `instance.json`. `gentle-browser`, `gentle-device`, `gentle-open` and `workspace` reach that app with it, not the one their own data folder implies; an explicit `GENTLE_SHELL_GPUI_DATA_DIR` wins. Not passed to WSL or command backends, which can't reach the app's loopback port. |
| `GENTLE_SHELL_GPUI_DIAGNOSTICS` | `shared/diagnostics.rs` | Any value but empty or `0` records resource diagnostics from launch (see [Diagnostics](#diagnostics)). |
| `GENTLE_SHELL_GPUI_WAYLAND` | `platform/display.rs` (`gentle_core::display_server`) | Linux: any value but empty or `0` keeps the window on Wayland under a Wayland session instead of XWayland; the in-app browser then can't embed (see [Linux](#linux)). Under WSLg (`WSL_DISTRO_NAME` set) Wayland is the default, because WSLg frames every XWayland window with a title bar the app can't remove; `0` goes back to XWayland. |
| `HOME` / `USERPROFILE` | `home.rs` (`home_dir`), `dirs` | Base of all homes and, on macOS/Linux, of the data dir. |

The app always passes `GENTLE_SHELL_INTERACTIVE_HOST=1` and the combined `PATH` to the backend (`LaunchSpec.env`), `GENTLE_SHELL_GPUI_INSTANCE` to agents on this computer, plus, for gentle-ai's managed install, the environment its supervisor would set (`docs/integrations.md`). The rest of the environment (provider keys, `GENTLE_SHELL_NO_AUTO_SETUP`, …) is inherited.

### Child process PATH

An app launched from Finder or a `.desktop` file inherits a minimal PATH, without nvm/fnm/mise; on Windows it inherits the PATH of whatever launched it, which misses what an installer added since. That is why `pi-rpc` (`launch.rs`, `search_path`) builds its own PATH:

1. Extra directories registered by the app (`pi_rpc::set_extra_path`, called by `setup::apply_toolchain_path` at startup and before each check).
2. The login PATH (`login_path`): on Unix, an interactive login shell's, `$SHELL -l -i -c "printf '__GENTLE_PATH_START__%s__GENTLE_PATH_END__' \"$PATH\""`, with a 5 s timeout; on Windows, the machine's and the user's `Path` saved in the registry (`reg query`, `%VARIABLES%` expanded). The last one read is saved in `<data dir>/gentle-shell-gpui/login-path.json`: a launch that finds one for the same shell starts with it, without waiting for the shell, and reads the login PATH again in the background; children started once that read lands get the new value. The first launch, one with another `$SHELL`, and the first use after `forget_cached()` read it before answering. A read that fails or times out never replaces a saved value.
3. The inherited PATH.
4. The `go install` folder (`GOBIN`, `GOPATH\bin` or `~/go/bin`) when it exists, without duplicates.

It is cached until `pi_rpc::forget_cached()`. Every child process that needs the user's tools must use `pi_rpc::child_path()` and be created with `pi_rpc::command` (on Windows it adds `CREATE_NO_WINDOW`).

The startup health check (`setup::run_checks` via `onboarding::Probe::run`, which opens onboarding when something required is missing) waits until an agent tab's backend has answered or failed to start (`SessionView::backend_settled`), at most 10 s, so its `gentle-shell --version`, `node --version` and friends don't compete with the first restored tab's boot on a cold disk. With no agent tab starting (`SessionView::backend_booting`: none restored, or none shown yet) it runs at once. Configuration and the onboarding screen opened before then run their own checks.

## Isolated testing

Rule: **never** test against the real app or data. Do not send keystrokes or clicks to an app the user has open, and do not edit their `workspaces.json`/`settings.json`.

### Your real setup, a separate app (trying a pull request)

To try a branch with your Gentle Shell, providers and sign-ins as they are, change only the app's data folder. The build gets its own window next to your installed app, with its own workspaces and settings:

```bash
git fetch origin pull/<N>/head:pr-<N> && git switch pr-<N>
cargo build --release
sandbox="$(mktemp -d)"
cp "$HOME/Library/Application Support/gentle-shell-gpui/settings.json" "$sandbox/"  # optional: your theme, no welcome screen
GENTLE_SHELL_GPUI_DATA_DIR="$sandbox" ./target/release/gentle-shell-gpui "$(mktemp -d)"
```

The branch must contain `shared/data_dir.rs`: an older one ignores the variable and opens your real data (or hands off to your running app and exits). Merge `main` into a local copy first (`git switch -c try-<N> pr-<N> && git merge origin/main`), or use a temporary `HOME` instead.

On Linux the settings are in `~/.local/share/gentle-shell-gpui/`; on Windows (PowerShell) `$env:APPDATA\gentle-shell-gpui\`, with `$env:GENTLE_SHELL_GPUI_DATA_DIR = "<folder>"` before running the exe. Unlike a temporary `HOME`, this also isolates the app on Windows.

What stays shared: agent tabs run your real Gentle Shell, so sessions, memories and sign-ins are the real ones, and an agent edits the folder you open (hence the empty `mktemp -d` folder above). The toolchain the app installs (Maestro, Java, music, the diagram renderer) isn't in the new folder; link it if a test needs it: `ln -s "$HOME/Library/Application Support/gentle-shell-gpui/toolchain" "$sandbox/toolchain"`.

Local agent tabs run in this machine's `gentle-shell-server`, the one beside the app's program (`target/<profile>/gentle-shell-server`: build it too, `cargo build -p gentle-shell-gpui -p gentle-shell-server`), else one on the PATH; with neither, the tab says so and how to build it (an installed app on Windows or Linux first downloads the server from its own release, see [How the updater consumes them](#how-the-updater-consumes-them)), and its Try again asks the server again (agents never run inside the app). An isolated app gets a server of its own, with its state in `<data dir>/server`, so it never meets your installed app's server or its agents. That server outlives the app: stop it with `GENTLE_SHELL_SERVER_DIR="$sandbox/server" ./target/release/gentle-shell-server stop` before deleting the folder.

### The headless server (`gentle-shell-server`)

`crates/server` builds `target/<profile>/gentle-shell-server`. Its state (socket, log) goes to `$GENTLE_SHELL_SERVER_DIR` when set, so a test server never meets your real one:

```bash
cargo build --release -p gentle-shell-server -p gentle-shell-gpui
export GENTLE_SHELL_SERVER_DIR="$(mktemp -d)"
./target/release/gentle-shell-server start     # or `run` in the foreground
./target/release/gentle-shell-server status
./target/release/gentle-shell-server stop
```

To reach a server from the app over SSH, install the binary on the other machine (`packaging/server/install.sh` or `install.ps1` from a release, or copy it into `~/.local/bin` or anywhere on its PATH), check that `ssh user@host gentle-shell-server version` works without a prompt, then in an isolated app (above) add `ssh://user@host` under Configuration → Remote access → Machines. `localhost` works too when this machine runs sshd. `gentle-shell-server install` keeps it running (systemd on Linux, launchd on macOS, the Run key on Windows). `cargo test -p gentle-shell-server` drives a server end to end through `stdio` (with a stand-in agent on Unix) and through its local endpoint on every system.

To try the install script before a release, package a server and point the script at the folder: `GENTLE_SERVER_BIN=target/release/gentle-shell-server packaging/server/package.sh aarch64-apple-darwin 9.9.9`, `(cd dist && shasum -a 256 gentle-shell-server-9.9.9-*.tar.gz > SHA256SUMS)`, then `GENTLE_SHELL_SERVER_BASE_URL=file://$PWD/dist sh packaging/server/install.sh --version 9.9.9 --prefix "$(mktemp -d)"`.

Over Tailscale instead: on the server machine (Tailscale up), `gentle-shell-server start --tailnet` (or `install --tailnet` on Linux), then add `tailscale://<its MagicDNS name>` in the app; this computer must be on the same tailnet, signed in as the server machine's owner. Without a real tailnet, `GENTLE_SHELL_TAILSCALE=<script>` stands in for the `tailscale` CLI, as the server's tests do.

### Temporary HOME (first run)

```bash
cargo build
HOME="$(mktemp -d)" ./target/debug/gentle-shell-gpui
```

With an empty `HOME` the data dir is different, so:

- `instance.json` is different: the build becomes the primary even if your app is open.
- There is no `settings.json`: the welcome screen opens (`features/welcome/`), and without `onboarding.done` it opens again on every launch with that same `HOME`.
- There is no `~/.gentle-shell` or `auth.json`: Gentle Shell shows up unconfigured and signed out.

On Linux, if `XDG_DATA_HOME` is set, point it at the temporary directory too. On Windows `HOME` does not change `%APPDATA%`; this method is for macOS and Linux.

### Clean machine (minimal PATH)

A temporary `HOME` is not enough to simulate a machine without Node or Gentle Shell: `pi-rpc` combines the login shell's PATH, which brings nvm, Homebrew, etc. back. To remove it, use a fake `SHELL` that prints a minimal PATH with the markers `login_shell_path` expects:

```bash
sandbox="$(mktemp -d)"
cat > "$sandbox/fake-shell" <<'EOF'
#!/bin/sh
printf '__GENTLE_PATH_START__%s__GENTLE_PATH_END__' "/usr/bin:/bin:/usr/sbin:/sbin"
EOF
chmod +x "$sandbox/fake-shell"
HOME="$sandbox" SHELL="$sandbox/fake-shell" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
  ./target/debug/gentle-shell-gpui
```

The inherited `PATH` is also reduced because it is combined after the login one. Side effects: terminal panels also use `$SHELL` (`features/terminal/mod.rs`), so they do not work in this mode; and the initial setup installs really write inside `$sandbox`.

Warning about the standalone launcher: `~/.gentle-shell/bin/gentle-shell` is a generated script with **absolute paths** to the real prefix (`<prefix>/runtime/node-<v>/bin/node`, `<prefix>/current/node_modules/gentle-pi/…`). Copying it into the temporary `HOME` or pointing `GENTLE_SHELL_BIN` at it runs the real Node and package; `bundled_install` and `config_home` derive the prefix from the launcher's location, so a copy does not find `runtime/` and detection is only partial. That environment is not a clean machine.

### Visual checks

Take screenshots of the sandbox window, not of the user's screen. On macOS:

```bash
screencapture -l <windowid> -o /tmp/shot.png
```

Get the window id from `CGWindowListCopyWindowInfo` (for example, a `swift` script that filters by the sandbox process PID). To reach a specific state, use `-p "text"` / `-p "!cmd"` and the CLI folder instead of simulating input.

If reaching a screen needs temporary code (forcing a state, an `eprintln!`, fake data), remove it before committing.

## Before committing

```bash
cargo fmt
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

CI runs clippy and the tests on macOS, Linux and Windows, but **not** `cargo fmt --check`: formatting is a local responsibility. `--locked` fails if `Cargo.lock` is out of date; commit the lock together with any dependency change. Clippy runs with `-D warnings`, so a `#[cfg(windows)]` with variables unused on macOS breaks CI on another platform (the existing pattern is `#[cfg_attr(not(windows), allow(unused_mut))]`, `features/setup/mod.rs`).

A change to a theme or to `ui::Palette::new` also changes the design-token board (`docs/design-tokens.svg`), and `cargo test` fails until it is regenerated with `UPDATE_DESIGN_TOKENS=1 cargo test -p gentle-shell-gpui --bin gentle-shell-gpui design_tokens`; commit the new board with the change (see [`design-system.md#token-board`](design-system.md#token-board)).

[`architecture.md`](architecture.md) also asks for a smoke test of the changed path; do it in an isolated environment.

### Testing conventions

| Kind | Where |
| --- | --- |
| Pure logic | In `crates/core`, a `#[cfg(test)] mod tests` module at the end of each file. If a rule can live in `core`, its test goes there, not in `app`. |
| `app` logic | `#[cfg(test)] mod tests` in the same file (`features/app_update/release.rs`, `features/notices/store.rs`, …). |
| File effects | Its own `tests.rs` file (`features/profiles/tests.rs`, `features/sessions/tests.rs`, `features/workspaces/tests.rs`) or shared helpers (`features/app_update/mod.rs`: `mod test_support` with `temp_dir`, `release`, `fake_bundle`). |
| `pi-rpc` | `mod tests` in `launch.rs`, `home.rs`, etc.; some Unix only (`#[cfg(all(test, unix))]`). |

There are no integration tests in `tests/` and no GPUI UI tests. File-based tests use `std::env::temp_dir()` with a unique name (`gs-…` prefix, PID and sometimes the time) and delete it at the end; see `platform/instance.rs` (`second_launch_is_forwarded_to_the_primary`). Functions with effects take paths as parameters (for example `bundled_candidates(home, local_app_data, windows)`) so they do not depend on the real `HOME`. What to test and what not to: [ADR-0003](adr/0003-behavior-preserving-refactors.md).

## Code conventions

They are in [`architecture.md`](architecture.md); the essentials:

- One folder per feature in `crates/app/src/features/<name>/` with `mod.rs` as the API; children with `impl` blocks and `pub(super)`.
- `shared/` only for pieces used by several features with no product logic; `platform/` for OS integration.
- Pure logic moves to `gentle-core` one complete behavior at a time ([ADR-0002](adr/0002-incremental-pure-core.md)); no traits for a single implementation.
- Behavior-preserving refactors, kept separate from behavior changes ([ADR-0003](adr/0003-behavior-preserving-refactors.md)); the history marks them with `(no behavior change)`.
- Modular monolith ([ADR-0001](adr/0001-modular-monolith.md)).

## Performance

The app must idle at ~0 % CPU and stay cheap during a long agent turn on any machine. What GPUI does, and the rules that follow:

- **A frame re-renders every ancestor.** `request_animation_frame` (which every repeating `with_animation`, `ui::pulse` and `Spinner` calls) notifies the view it sits in, and a dirty view dirties all its ancestors. A cached view (`.cached(..)`) that re-renders also rebuilds every cached view inside it (GPUI refreshes its subtree), so caching a child of a view that redraws buys nothing. A pulsing dot drawn in a conversation would re-render the whole `SessionView` on every frame of a turn; an agent's indicators therefore move on its live layer (`shared/overlay.rs`), a view drawn after the agent's, outside it: their frames redraw only the layer and the window root, and the cached agent pane is reused.
- **`render` does no O(transcript) work.** Anything derived from all items (scroll estimate, rail marks) is computed when the transcript changes (`sync_view` → `TranscriptList::prepare`) and cached; a card's text and line counts are built on its row's first draw and cached; `render` reads the cache. Draw many marks in one `canvas` with one hitbox, not one interactive element each (`session/view/rail.rs`).
- **No copies of long text per frame.** Keep bodies as `SharedString`s built in `prepare` and clone those; find tails from the end (`rfind`), never by scanning from the start.
- **Animations stop.** Looping indicators only while something truly runs: a backend that exits mid-turn settles its stream and tools (`Transcript::interrupt`). One-shot animations run on their own clock and request frames only while they last, and skip when `cx.reduce_motion()` is set.
- **Polls notify only on change** and back off when the window is inactive or the thing they watch isn't on screen (music, file viewer, git, devices).
- **Every process the app starts has an owner that stops it**, on close and on quit, with a bound on how long quitting waits: backends get SIGTERM first (the launcher forwards it to Pi, which stops its agents' detached jobs), then a kill of their process group; the device hub reclaims a hub orphaned by a crash; `agent-device`'s daemon stops on quit. Always `wait()` after `kill()`. Work that quitting stops and a person would miss (an agent's turn, its subagents and jobs, a terminal's running command, unsaved edits) is counted in `workspace/quit.rs`, which asks before ⌘Q or the close button quits: new long-running work belongs there too.

To measure, run the release build in an isolated `HOME` and sample it: `ps -o %cpu=,rss= -p <pid>` every couple of seconds for CPU and memory, `sample <pid> 10` (macOS) for where the main thread spends its time. A long conversation can be loaded by a temporary scaffold that calls `Transcript::load_messages` with synthetic messages and leaves a turn running; remove it before committing.

### Diagnostics

For a report from someone else's machine ("it eats CPU with many agents", "this theme is heavy"), the app records itself. In **Configuration › General › Diagnostics** the person presses *Start recording*, reproduces the problem, and presses *Stop and show file*, which reveals the file in Finder or Explorer to drag into the issue (`features/settings/diagnostics.rs`). To record from launch instead, quit the app and start it with `GENTLE_SHELL_GPUI_DIAGNOSTICS=1` or `--diagnostics` (a launch while it runs is forwarded and records nothing). Every second `features/diagnostics/` appends one JSON line to `<data dir>/gentle-shell-gpui/diagnostics/diagnostics-<UTC>.jsonl`:

- **The app process:** CPU, memory, windows, the active theme and its scene motion.
- **Frames requested by source line:** `ui::request_animation_frame` (call it instead of `window.request_animation_frame`), `ui::request_frame_in`, `ui::request_slow_frame` and the live indicators (`ui::pulse`, `ui::spinner`, `ui::shimmer`, `ui::orbit`), counted with `#[track_caller]` (an indicator on an agent's live layer counts under the line that builds it); renders of `Workspace`, `SessionView`, `LiveLayer` and `TerminalView`; wakeups of the poll loops that call `shared::diagnostics::tick()`. A repeating `with_animation` isn't counted by line; it shows in the renders.
- **Every tab:** its subagents and jobs (total and running), conversation items, the RPC records and kilobytes its backend sends per second, and the whole process tree under the backend (subagents, jobs, tools): process count, summed CPU and memory, the heaviest executables.
- **How each tab's backend started** (`StartupClock`), so a slow first launch can be read: when the tab started its backend, in milliseconds since the app launched, and when each step ended, in milliseconds since that start: the launch spec resolved (the login `PATH` and the launcher lookup), the backend spawned, its first RPC record arrived, `get_state` answered, `get_messages` answered, and, for a resumed conversation, when it showed from its session file. The report's "conversation at" is whichever came first, marked "from its session file" when that was it. A restart starts a new one.
- **The login `PATH` read** (the login shell; the registry on Windows), which a tab's first start waits for: when it started since launch, how long it took, and whether it timed out (5 s) so the inherited `PATH` was used.
- **The app's other children** (terminals, the device hub) with their trees.

A line holds numbers, source locations and executable names only: no prompts, paths, arguments or project names, so the file can be attached to an issue as is. It stops at 64 MB; the newest 10 recordings are kept. Off, each hook is one relaxed load of an atomic flag; the startup steps are a few `Instant`s a tab keeps either way, read only while recording. `gentle-shell-gpui --diagnostics-report [FILE]` prints the ranking (`gentle_core::diagnostics::report`) and a *Backend startup* section with every login `PATH` read and every tab start, step by step (`not recorded` for recordings made before these steps existed).

#### Crash log

A panic is written to `<data dir>/gentle-shell-gpui/crash.log` before Rust's own hook prints it to stderr (`features/diagnostics/crash.rs`, installed first thing in `main`, so the agents' commands that run the same binary write there too). A release build on Windows has no console, and a panic where Rust can't unwind (a window procedure or another callback from the system) aborts the process (`0xc0000409`, fast-fail 7) with nothing else to read, so this file is where such a crash is explained. Each entry (`gentle_core::diagnostics::crash_entry`) starts with `===`, the time in UTC, the version and the system, then the thread, the source location, the message (cut at 4 KB) and the backtrace with every frame's address; on Windows also the `image base`, so a frame's address minus it can be compared with the *Fault offset* of the event log. When it exists, **Configuration › General › Diagnostics** shows a *Show crash log* button. Unlike a recording, a panic message may quote text from the app (a file name, part of a prompt): read the entry before attaching it to an issue. A crash that is not a panic (an allocation failure, a stack overflow, a fault in native code) does not reach the hook and leaves no entry.

## Commits and pull requests

Prefixes used in `git log`:

| Prefix | Use |
| --- | --- |
| `feat(<area>):` | New behavior (`feat(welcome): …`). |
| `fix(<area>):` | Fix (`fix(windows): …`, `fix(session): …`). |
| `refactor(<area>):` | Reorganization; ends in `(no behavior change)`. |
| `test(<area>):`, `docs:`, `perf:`, `ci:` | Less frequent. |
| `release: X.Y.Z` | Only the version bump (`Cargo.toml` + `Cargo.lock`). |

The area is usually the feature name (`session`, `providers`, `app_update`) or the platform. The subject describes the observable effect, in English and lowercase after the colon.

One PR per change, from a `feat/…` or `refactor/…` branch. PRs are merged with a merge commit (no squash): the branch history is kept and the merge carries the PR title with its number (`Welcome screen: … (#9)`).

## CI

| Workflow | Triggers | What it does |
| --- | --- | --- |
| `ci.yml` (CI) | `push` to `main` and `pull_request`, both with `paths-ignore: ["**.md", "packaging/icons/**"]` | Matrix `macos-latest`, `ubuntu-latest`, `windows-latest` (`fail-fast: false`): `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked`, without debug info (`CARGO_PROFILE_DEV_DEBUG=0`). Cache `Swatinem/rust-cache@v2`, saved only on `main` (`save-if`); pull requests restore it. |
| `cache-warm.yml` (Cache warm) | `push` to `main` touching `Cargo.lock`, `**/Cargo.toml`, `cache-warm.yml` or `release.yml`; `workflow_dispatch` | Builds `--profile dist` for the four targets and saves the cache with `shared-key: dist-<target>`. It exists because a tag can only restore caches from the default branch. |
| `release.yml` (Release) | Tags `v*`; `workflow_dispatch` (dry run) | See [Releases](#releases). |
| `security.yml` (Security) | `pull_request`, `push` to `main`, Mondays, `workflow_dispatch` | `cargo-deny`, dependency review, `zizmor` on the workflows and the PR risk report. See [`security.md`](security.md). |

Every workflow has a read-only token unless a job needs more, actions are pinned to a commit SHA (Dependabot updates them), and checkout doesn't keep credentials.

Concurrency: CI uses `group: ci-${{ github.ref }}` with `cancel-in-progress: true` (a new push to the same branch cancels the previous one); Cache warm also cancels; Release uses `cancel-in-progress: false`.

A change that only touches Markdown or `packaging/icons/` does not run CI.

Caches: GitHub keeps 10 GB per repository and evicts the least recently used past that. Main's CI caches (~3.7 GB for the three systems) and Cache warm's `dist` caches (~2.9 GB for the four targets) have to fit; a pull request that saved its own would evict them and the next build would start cold (15–18 min instead of 2–4). That is why only `main` saves, and why the CI run on `push` to `main` after a merge isn't redundant: it refreshes the cache every pull request starts from.

### Dependency updates

Dependabot (`.github/dependabot.yml`) opens weekly PRs, a week after each release (cooldown): one for all GitHub Actions, one for the crates' minor and patch bumps, and one per major bump (in `0.x`, `0.9 → 0.10` counts as major). They go through CI and Security like any PR; a bump that doesn't compile is closed with the reason.

It ignores the crates that move with GPUI: `gpui-kit` and `resvg`/`fontdb`/`gtk` majors, and `gpui-pre` entirely. Upgrade them by hand, together: bump `gpui-kit`, set `gpui-pre` (dev-dependency) to the exact GPUI version it brings (`cargo tree -i gpui-pre`), then align `resvg` and `fontdb` with the ones GPUI uses and `gtk` with `wry`'s (`cargo tree -d` shows duplicates). Check the app in a temporary `HOME` before merging.

## Releases

Assets produced by `release.yml` (the updater consumes the `gentle-shell-gpui-*` names; `install.sh` and `install.ps1` the `gentle-shell-server-*` ones):

| Platform | Runner / target | Assets |
| --- | --- | --- |
| macOS Apple silicon | `macos-latest`, `aarch64-apple-darwin` | `gentle-shell-gpui-<v>-macos-aarch64.dmg`, `.zip`; `gentle-shell-server-<v>-macos-aarch64.tar.gz` |
| macOS Intel | `macos-latest` (cross-compiled), `x86_64-apple-darwin` | `gentle-shell-gpui-<v>-macos-x86_64.dmg`, `.zip`; `gentle-shell-server-<v>-macos-x86_64.tar.gz` |
| Windows | `windows-latest`, `x86_64-pc-windows-msvc` | `gentle-shell-gpui-<v>-windows-x86_64.zip` (exe), `…-windows-x86_64-setup.exe`; `gentle-shell-server-<v>-windows-x86_64.zip` |
| Linux | `ubuntu-22.04`, `x86_64-unknown-linux-gnu` | `gentle-shell-gpui-<v>-linux-x86_64.tar.gz` |
| Linux server | `ubuntu-24.04` / `ubuntu-24.04-arm`, `x86_64`/`aarch64-unknown-linux-musl` | `gentle-shell-server-<v>-linux-x86_64.tar.gz`, `…-linux-aarch64.tar.gz` (static) |
| All | `ubuntu-latest` | `install.sh`, `install.ps1` (copied from `packaging/server/`), `SHA256SUMS` (`sha256sum` of the fourteen files) |

Workflow steps:

1. `version`: reads `[workspace.package] version` from `Cargo.toml`. On a tag, it fails if `GITHUB_REF_NAME != v<version>`; on `workflow_dispatch`, the optional `version` input must match.
2. `build`: restores the `dist-<target>` cache (`save-if: false`), installs libraries on Linux and packages: `packaging/macos/bundle.sh <target> <v>` (with `MACOSX_DEPLOYMENT_TARGET=11.0`, ad hoc signing `codesign --sign -`, zip with `ditto` without `._*`, DMG with a shortcut to `/Applications`) and `packaging/server/package.sh <target> <v>` (the server, ad hoc signed, with its README), `packaging/linux/package.sh <target> <v>` (binary, `.desktop`, `icon-512.png`), and on Windows `cargo build --profile dist`, `Compress-Archive`, `ISCC` on `packaging/windows/installer.iss` (installs Inno Setup with `choco` if missing) and `packaging/server/package.ps1` (the server, static CRT, checked like the app).
3. `server-linux`: on a native runner per architecture, installs `musl-tools` (ring's C code) and runs `packaging/server/package.sh` for the `*-unknown-linux-musl` target; fails unless `file` says the binary is statically linked (or static-pie linked), and runs it once.
4. `release`: copies the two install scripts, checks that all fourteen files are present, writes `SHA256SUMS` and, only on `push`, publishes with `gh release create --verify-tag --generate-notes`, title `Gentle Shell <v>`. A version with `-` (`0.2.0-rc.1`) is published as `--prerelease`. On `workflow_dispatch` it uploads everything as a `release-dry-run-<v>` artifact without publishing.

### Cutting a release

1. On an up-to-date `main` (a full clone, not shallow), run `scripts/credits.sh`. It regenerates `CREDITS.md`, the list Configuration › About shows, from the git history. If someone appears without an `@login` (or twice), add a line for their address to `.mailmap` and run it again. If the file changed, commit it on its own (`docs(credits): update contributors`).
2. Change `version` in `[workspace.package]` of the root `Cargo.toml` and run `cargo check` so `Cargo.lock` updates.
3. Commit only those two files: `release: X.Y.Z`. Push to `main`.
4. Wait for CI on `main` to pass (and Cache warm, which triggers because `Cargo.lock` changed, so the tag reuses the cache).
5. Optional: dry run from Actions → Release → Run workflow.
6. `git tag vX.Y.Z && git push origin vX.Y.Z`.
7. Check that the release has all fifteen files (`SHA256SUMS` included).

### How the updater consumes them

`crates/app/src/features/app_update/`:

| Module | Role |
| --- | --- |
| `network.rs` | `GET https://api.github.com/repos/Gentleman-Programming/gentle-shell-gpui/releases/latest` (or `releases/tags/v<version>` for the repair), download with SHA-256 and progress. |
| `release.rs` | Only counts published releases, not `draft`, not `prerelease`, with a stable `vX.Y.Z`. `asset_name(version, os, arch)` picks `macos-<arch>.zip`, `windows-x86_64.zip` or `linux-x86_64.tar.gz` (there is no asset for Linux/Windows aarch64). `expected_digest` reads `SHA256SUMS`. `is_dev`: `0.0.0` or a non-stable version does not check at startup. |
| `cache.rs` | `app-update.json`: 6 h cache (`TTL_MS`) and skipped version. |
| `archive.rs` | Safe zip and tar.gz extraction. |
| `install.rs` | `install_target`: on macOS replaces the `.app` that contains the executable (without a bundle, or under `AppTranslocation`, it does not install); on Linux the executable (keeps permissions); on Windows the running exe. On Windows and Linux it rejects executables under `target/[<triple>/]{debug,release,dist}/` (`in_cargo_target`). |
| `repair.rs` | `repair_server`: an installed app (not a Cargo build) on Windows or Linux, with a stable version, that finds no `gentle-shell-server` beside it nor on the PATH downloads its own version's archive (`releases/tags/v<version>`, not `latest`), verifies it against that release's `SHA256SUMS`, and puts the server it holds beside the app with the update's `replace_server` (staged and renamed, so a failure leaves no partial file). Once per app run; it runs on the thread that reaches this machine's server. It exists because 0.1.31's updater replaced only the app. If it can't (macOS, a development version, no network, a digest mismatch), the tab shows the usual "isn't beside this app nor on the PATH" message plus the reason. |
| `relaunch.rs` | Process that reopens the app on exit; `remove_leftovers` deletes at startup the `gentle-shell-gpui.exe.old` left by an update on Windows. |

Therefore: renaming an asset, changing the `SHA256SUMS` format or the binary name (`BINARY = "gentle-shell-gpui"`) breaks updates for versions already installed. Prereleases are never offered inside the app. The updater does not use the DMG or the `setup.exe`.

## Platform notes

### macOS

- `packaging/macos/Info.plist` (identifier `io.github.ismaelosuna7824.gentle-shell-gpui`, `@VERSION@` and `@MIN_MACOS@` replaced by `bundle.sh`; the identifier predates the move to Gentleman-Programming and stays, since changing it makes macOS treat the app as a different one: its permissions and saved state). `GENTLE_BIN=<path>` packages an already built binary.
- Outside a `.app` (`cargo run`), `platform/icons.rs` (`set_dock_icon`) sets the Dock icon at runtime from `icon-512.png`; inside the bundle it uses `AppIcon.icns`.
- Ad hoc signing, not notarized: Gatekeeper blocks the first launch ([install](install.md#easiest-download-a-release)). `bundle.sh` clears xattrs before signing because they would break the seal.

### Windows

- `main.rs`: `#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]`. A release build has no console (no visible `stderr`); a debug build does.
- Every child process goes through `pi_rpc::command` (`CREATE_NO_WINDOW`) so it does not open console windows.
- `crates/app/build.rs` embeds `packaging/icons/icon.ico` (resource 1, the one GPUI uses for the window) and the package version with `embed-resource`.
- `installer.iss`: per user (`PrivilegesRequired=lowest`), in `{localappdata}\Programs\Gentle Shell`, `CloseApplications=yes`, `RestartApplications=yes`. Do not change `AppId`: Windows identifies updates and the uninstaller by it.

### Linux

- GPUI only applies the window icon on X11: `platform/icons.rs` (`window_icon`) scales it down to 128 px because of `_NET_WM_ICON` limits. `app_id` is `dev.gentle-shell.gpui`, the same as `StartupWMClass` in `packaging/linux/gentle-shell-gpui.desktop`.
- The built-in browser uses WebKitGTK as a child of the X11 window (`wry` with `x11`, `gtk`); Wayland has no child windows. So under a Wayland session with XWayland (`WAYLAND_DISPLAY` and `DISPLAY` both set) `app::run` starts GPUI on X11 with `Application::with_windowing`, given the session's environment without `WAYLAND_DISPLAY` (`platform/display.rs`, decided by `gentle_core::display_server::linux_window`), and `browser/linux.rs` limits GTK to its X11 backend (`gdk::set_allowed_backends`). The process environment is left alone, so terminals and agents still see `WAYLAND_DISPLAY`; programs GPUI launches (`open_url`, `xdg-open`) get the X11 environment. `GENTLE_SHELL_GPUI_WAYLAND=1` keeps the window on Wayland, and agent tabs then let Gentle Shell open the design canvas in the browser (`design_launch_env`). Costs of XWayland: fractional scaling can look soft where the compositor scales X11 apps itself, IME goes through XIM, no compositor blur behind the window (GPUI's X11 backend never asks for it).
- At runtime `libwebkit2gtk-4.1-0` is required. It already pulls in GStreamer (`libgstreamer1.0-0`, `libgstreamer-plugins-base1.0-0`), which the app also links for video theme backgrounds (`platform/video/linux.rs`: `filesrc ! decodebin ! videoscale ! videoconvert ! appsink`). Playing a video also needs GStreamer's plugins: `gstreamer1.0-plugins-base` (decodebin, videoconvert, videoscale, appsink), `gstreamer1.0-plugins-good` (MP4/MOV and WebM demuxers, VP8/VP9) and, for H.264/HEVC, `gstreamer1.0-libav`. A missing decoder is reported as a codec error naming it; the picture of the theme stays.

### Icons

Source: the `ROSE` art in `crates/app/src/shared/banner.rs`. After editing it, on macOS:

```bash
packaging/icons/generate.sh
```

It runs `generate.py` (SVG), `render.swift` (PNG in several sizes), `iconutil` (`AppIcon.icns`) and `ico.py` (`icon.ico`), and writes `icon-1024.png`, `icon-512.png`. CI never runs it: commit the results. `icon-512.png` is embedded in the binary with `include_bytes!`, so an icon change requires a rebuild.

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `cargo run` opens no window and exits | Another instance (your installed app) received the request. Use a temporary `HOME`. |
| `gentle-shell was not found on your PATH` | `resolve_backend` found no launcher. Install `gentle-pi`, or set `GENTLE_SHELL_BIN`. |
| Node is not found when launched from Finder/`.desktop` | The app inherits a minimal PATH. Check that your login shell (`$SHELL -l -i`) exports the nvm/fnm/mise PATH and responds in under 5 s; extra output does not matter (it is trimmed between markers). After installing something, `pi_rpc::forget_cached()` recomputes the PATH. A launch starts with the login PATH saved by the last one (`login-path.json`): a change to your rc files reaches the agents started after its background read lands. |
| Profiles, model routes or permissions stopped applying after updating Gentle Shell to 4.7 | The standalone install reads its config from `<prefix>/config/gentle-ai`, not from `~/.gentle-shell/gentle-ai`. `main.rs` calls `pi_rpc::adopt_standalone_config()` at startup: it copies what is missing once (does not overwrite; leaves the `.adopted-standalone-config` marker) and reports on `stderr`. |
| A global `gentle-pi` on the PATH is not used | The standalone install, or on Windows gentle-ai's managed install (`bundled_launcher`), wins unless you set `GENTLE_SHELL_BIN`. |
| Windows: Setup offers "Open terminal" with `gentle-ai` for Gentle Shell | The app runs gentle-ai's managed install (`%LOCALAPPDATA%\gentle-shell\install`), which gentle-ai updates and repairs: run `gentle-ai` and use its Gentle Shell screens. |
| The welcome screen appears on every launch | `onboarding.done` is missing from `settings.json` in the data dir (normal with a temporary `HOME`). |
| The app does not offer or does not install an update | Not offered: development version (`is_dev`), 6 h cache in `app-update.json`, skipped version, or the latest release is a prerelease. Not installed: binary outside a `.app` (macOS) or under `target/` (`install_target`). |
| Signing in to or out of a provider restarts the tabs | The backend only reads credentials at startup; this is intentional (README, Providers). |
| CI fails only on Linux | Missing system libraries, or code under `cfg(target_os = "linux")` that is not compiled on macOS; check the clippy warnings for that platform. |
| `--locked` fails in CI | `Cargo.lock` was not committed after changing dependencies or the version. |

## Checklist

### Pull request

- [ ] One feature or fix per PR; refactors separate and marked `(no behavior change)`.
- [ ] Code in its feature's folder; pure logic in `gentle-core` with tests.
- [ ] Tests for new rules, limits or errors; file-based ones use unique temporary directories.
- [ ] `cargo fmt`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`.
- [ ] Smoke test in a temporary `HOME`; screenshots only of the sandbox window.
- [ ] No temporary code for reaching states.
- [ ] `Cargo.lock` included if it changed; new crates come from crates.io and are named in the PR description.
- [ ] `architecture.md` or an ADR updated if a boundary changes; README if something visible changes.
- [ ] Commits prefixed `feat|fix|refactor|test|docs(<area>):`.

### Release

- [ ] `main` green in CI.
- [ ] `scripts/credits.sh` run; `CREDITS.md` committed if it changed.
- [ ] `version` changed in `[workspace.package]`, `cargo check` run, `release: X.Y.Z` commit with `Cargo.toml` and `Cargo.lock`.
- [ ] CI for that commit green (and Cache warm finished).
- [ ] Optional: Release dry run.
- [ ] Tag `vX.Y.Z` matching the workspace version, pushed.
- [ ] Release published with 7 assets and `SHA256SUMS`; names unchanged.
- [ ] If stable, the previously installed version offers the update (Settings → App → Check for updates).
