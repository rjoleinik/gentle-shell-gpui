<a id="top"></a>

# Features

Everything the Gentle Shell app does, screen by screen. The [README](../README.md) is the short tour; this page is the full reference. To install the app, see [Install](install.md).

| Section | What's in it |
| --- | --- |
| [How it works](#how-it-works) | One Gentle Shell per tab, and the limits of an RPC host. |
| [Your workspace](#your-workspace) | Workspaces and tiling, vertical tabs, `gsd` and the folder explorer, terminals, files, Git, the command palette, sessions, instances, notifications and the system monitor. |
| [The conversation](#the-conversation) | Start screen, streaming answers and tool cards, the composer, attachments, session chips, changed files and sounds. |
| [Generative UI](#generative-ui) | Diagrams, panels, run plans, change review, sequence diagrams, data models, state machines, timelines and HTML pages. |
| [Agents and control](#agents-and-control) | Agents, profiles, permissions, review mode, where agents run, providers, and usage. |
| [Build, test and preview](#build-test-and-preview) | Gentle Design, the in-app browser, devices, Maestro and architecture docs. |
| [Make it yours](#make-it-yours) | Configuration, themes, animated backgrounds, music and the water reminder. |
| [Known gaps](#known-gaps) | What is missing or not tested yet. |

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="how-it-works"></a>

## How it works

### One Gentle Shell per tab — The app hosts, Shell does the work

A native desktop app for [Gentle Shell](https://github.com/Gentleman-Programming/gentle-shell), built in Rust with [GPUI](https://gpui.rs) and [GPUI Kit](https://github.com/longbridge/gpui-kit). Use Gentle Shell from a window instead of a terminal. The layout follows [Tern](https://stencil.so/tern): translucent glass chrome, tabs in the title bar, a centered composer, and tool calls shown as cards.

The app does not reimplement Gentle Shell. Each tab starts `gentle-shell --mode rpc` and talks to it over Pi's [RPC protocol](https://pi.dev/docs/latest/rpc), so el Gentleman, ODD, Gentle Agents, permissions, Engram memory, review, skills and every extension run unchanged. The app sets `GENTLE_SHELL_INTERACTIVE_HOST=1`, which enables `ask_user_question` dialogs and the live helper activity feed. Gentle Shell's own screens are terminal-UI components that never reach an RPC host, so the app rebuilds them natively from the same files and events.

<details>
<summary><kbd>More</kbd> <strong>Limits of an RPC host</strong> — what a window can't do that the terminal can</summary>

<br>

- With a Gentle Shell older than 4.8 (no Desktop channel): no model, tokens or cost for live helpers, no Claude subscription windows, and helpers and background jobs can only be stopped by the agent.
- Auto permission mode may refuse actions: Gentle Shell does not count RPC input as a live human decision.

</details>

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="your-workspace"></a>

## Your workspace

### Workspaces and tiling — Every project in its place

Manage Desktop workspaces from your terminal with the installed `gsd` command:

```sh
gsd workspace list --json
gsd workspace current
gsd workspace create frontend .
gsd workspace switch frontend
gsd workspace rename frontend web
gsd workspace set-root web ./src
gsd workspace remove web --force
```

`gsd workspace --help` lists the commands. Relative paths are resolved from the calling terminal. List and current read the live state when Desktop is open, otherwise the last saved state; mutations start Desktop if needed. Switching keeps other agents running. Changing a root only affects Files and future tabs; existing tabs keep their own working folders. Removing a workspace closes its tabs and stops its agents, but keeps files and conversations; `--force` explicitly confirms this. Each workspace still has one root. Use `gsd ./workspace` to open a directory literally named `workspace`.

Named workspaces (each with its own folder and tabs), saved and restored; agents in other workspaces keep running while you switch. An agent tab is named after its conversation, as Tern does: after your first prompt the tab's model writes a short title (2–6 words, in the prompt's language; one quick extra request with no tools or thinking) and the session takes it as its name. Until it arrives the tab shows your first prompt's first line; `/name` or a name Gentle Shell gives the session wins over it. Restored tabs show their name from the first frame, before they are opened again. A restored agent tab shows its conversation, read from its session file, while its Gentle Shell starts; what you type waits in the composer until it's ready. A dot on the title bar's workspace chip says an agent in another workspace is working (accent) or needs you (amber) (with vertical tabs, each project row also carries its own dot), and the switcher (⌃⌘K) shows which: "working" or "needs you" on each workspace.

Closing a workspace's last tab (⌘W, the tab's close button or its menu) asks whether to close the workspace too: **Close workspace** removes it and shows the one you used before it, **Keep it open** keeps it as before, and **Don't ask again** remembers the answer. **Configuration → General → Workspaces** changes it later (Ask, Close workspace or Keep it open). With only one workspace nothing is asked and it stays. Files and conversations stay on disk either way.

<details>
<summary><kbd>More</kbd> <strong>Switching, panes and tiling</strong></summary>

<br>

Tabs split into panes: agent, terminal or file. Panes tile like Hyprland's dwindle: ⌘D adds a pane by splitting the focused one along its longer side, so panes spiral in instead of lining up in one row (a pane too small to halve opens the new one as a tab). Split right and split down (⌘⇧D) sit in the menu, and the palette adds split left and split up. Panes have no header: new pane, split down and close pane (⌘W) sit in the title bar and act on the focused pane; hovering the close button marks the pane it would close, and its tooltip names it. Closing an agent that is working or waiting for your answer asks first. Quitting (⌘Q, Ctrl+Q elsewhere, the menu or the window's close button) asks too when it would stop something, and says what: agents at work or waiting for your answer, subagents and background jobs (quitting stops every agent's backend with them), commands running in this computer's terminals, and files with unsaved edits; **Cancel** keeps everything, **Quit anyway** quits. With nothing running it quits at once. Closing the shown tab goes back to the tab you were on before it, if it is still open. Every close can be undone: the notice that follows reopens it, and so does ⌥⌘T (Ctrl+Alt+Shift+T elsewhere, also in the palette and menu), most recent first: agents come back with their conversation, in the same place in the layout. The palette moves focus between panes by direction (Focus pane left / right / up / down) and resizes the focused pane (Resize pane left / right / up / down): a resize moves the focused pane's nearest border in that direction, like tmux — the border on that side moves outward and grows the pane when there is one, otherwise the border on the opposite side moves the same way and shrinks it. Pane mode, also from the palette, stays on for several actions at once: `h j k l` move focus (visible browser cards included, even under a floating card: the chosen card shows the pane highlight, `z` zooms or restores it, split, close and resize do nothing until a pane is chosen, and leaving the mode on a card gives it the keyboard), `H J K L` resize, `v` / `s` split right / down, `x` closes the pane, `z` zooms or restores it, and Esc or Enter leave it, as does clicking into a pane or anything else that takes the keyboard (a PANE badge shows in the title bar while it's on). ⌘] / ⌘[ move focus (F6 / Shift+F6 on Windows and Linux). Drag a divider to resize. Drag a pane's grip onto another pane: near an edge it moves to that side (the zone lights up), in the middle the two swap. Drag a tab of the same workspace (from the sidebar or the tab bar) onto a pane of the shown tab to split it: near an edge its panes join on that side, in the middle along the pane's longer side, as ⌘D does; the dragged tab is gone and its agents keep running. No zone lights up on the shown tab itself, on a tab of another workspace, or on a pane too small to halve. To leave a split, drag the pane's grip onto a tab in the tab bar or the sidebar: the pane gets a tab of its own in that place (a pinned tab's pane stays among the pinned tabs), and the panes it leaves keep their layout; dropped on another workspace's row in the sidebar, it moves to that workspace in a tab of its own. The title-bar panes menu and the palette also have **Move to new tab** (the focused pane, in a tab of its own right after this one) and **Unsplit tab** (every pane in its own tab, in order, the focused one still shown); agents keep their session. ⌃⌘K switches workspace. The sidebar remembers whether it was open.

Keyboard commands reach the main actions directly: ⌘1…⌘9 (Ctrl+1…9 elsewhere) go to tab N (9 is the last tab), ⌃⌘] / ⌃⌘[ (Ctrl+Alt+Page Down / Page Up elsewhere) go to the next / previous workspace in the sidebar's order and ⌃⌘1…⌃⌘9 (Alt+1…9 elsewhere) to workspace N (9 is the last one), ⌥⌘] / ⌥⌘[ (Ctrl+Shift+Page Down / Page Up elsewhere) go to the next / previous agent tab in this workspace, skipping terminal, file and canvas tabs (all of them wrap around, and the palette lists them as Next / Previous workspace and Next / Previous agent with the keys bound now), ⌘L (Ctrl+Shift+L) focuses the composer, ⌘⇧B (Ctrl+Shift+B) focuses Files, and ⌘⇧G (Ctrl+Shift+G) focuses the Git changes list. Press ⌃Space (Ctrl+Space) for a one-shot leader, then one more key: `h j k l` focus the pane or visible browser card to the left, below, above or right (on macOS the leader also works with the keyboard inside a page, acting from its card, and the page never receives that chord: change or turn off `leader` in the keymap file to keep it for a site; on Linux and Windows click the card header first), `z` zooms the focused pane to fill its tab or restores the unchanged split (also **Zoom pane** / **Restore split** in the Panes menu; with Ctrl+A configured as leader, press Ctrl+A then `z`), `v` / `s` split right / down, `x` close a pane, `u` reopen the closed one, `c` / `t` / `Shift+C` open an agent / terminal / canvas tab, `Shift+A` / `Shift+T` split the focused pane with an agent / a terminal, `n` / `p` next / previous tab, `1…9` go to tab N, `i` focus the composer, `f` focus Files, `g` focus Git changes, `b` toggle the Files sidebar, `Shift+B` compact or expand the tab sidebar, `w` browse the tabs in the sidebar (arrows move, Enter opens, Esc returns; `j k gg G` with Vim keys on; with horizontal tabs or the icon rail it opens the palette on Tabs), `:` (or `Shift+;`) open the command palette, `Shift+W` switch workspace, `}` / `{` next / previous workspace, `]` / `[` next / previous agent tab, and Space toggle pane mode. Esc cancels and returns focus to where it was. While a sequence is pending (the leader, or `g` of `gg` in a list) and in pane mode, a which-key panel at the bottom of the window lists the keys that can come next and what they do. The app owns ⌃Space, so a lone ⌃Space no longer reaches programs in a terminal (Emacs' set-mark, a tmux prefix, the NUL byte): press it twice to send it there, or set `"leader": null` in the [keymap file](integrations.md#keymap-file-sharedkeymaprs-gentle_corekeymap) to turn the leader off. On macOS, ⌃Space is also the system shortcut to switch input sources, which the system takes before the app: turn it off in System Settings › Keyboard › Keyboard Shortcuts › Input Sources to use the leader there. Tooltips, the title-bar menus and the palette's rows name the keys bound to each command right now, your `keymap.json` changes included.

</details>

---

### Optional vertical tabs — Projects and agents at a glance

Tabs remain horizontal by default. To move them to the left, choose **Configuration → Appearance → Panels & tabs**, use the title-bar layout button, right-click the empty area of the tab strip, or search **View: Show tabs vertically** in the command palette. The selection is saved across launches. **Files / Changes / Branches** always occupies a separate right sidebar; ⌘B (Ctrl+B on Windows/Linux) toggles Files without affecting tab placement.

<details>
<summary><kbd>More</kbd> <strong>Project navigator, pinning and tab actions</strong></summary>

<br>

Drag the inner edge of the vertical sidebar to resize it (200–480 px, at most 40 % of the window); double-click the edge to reset its remembered expanded width to 260 px. Dragging only changes the width: both edges clamp, so a drag never hides, compacts or reopens a panel. **Configuration → Appearance → Panels & tabs** hides and shows the navigator; hiding keeps the tab placement, the active tab and the saved width, and showing it again restores them. Compacting to the icon rail is a separate choice that also leaves the navigator visible.

The current project stays on the title bar's workspace chip in both placements; with vertical tabs a **+** next to it is **New workspace**. Every **New workspace** (that **+**, the sidebar's and the icon rail's folder button, the right-click menus) opens the palette on Workspaces, like **Search workspaces…** (⌃⌘K, Ctrl+Alt+K elsewhere): type a name to create a workspace in the current folder, or **Browse folders…** to pick any folder in the explorer (⌘O); a folder with no workspace gets one. Under **Recent folders** it lists the folders you last opened or closed as workspaces that have none open now (deleted workspaces included), most recent first; choosing one opens a workspace there again. To use the icon rail, click the button beside the sidebar's search field, press ⌃Space Shift+B (Ctrl+Space Shift+B), run **Compact or expand the tab sidebar** in ⌘K, check **Compact sidebar** in the workspace chip's menu or the right-click menu on empty sidebar space, or choose **Navigator style → Icon rail** in **Configuration → Appearance → Panels & tabs**; the rail's top button (or the same keys) expands it again. In the rail each project is a tile with its sessions under it; a click on the tile opens or closes it, like the sidebar's groups (the same saved state, open by default), and a session opens its tab. A closed tile shows its agents' activity on its edge and its tab count in the corner, and names its tabs on hover; **+** under the current project (or an empty one) adds a tab. The vertical sidebar is built like the Files sidebar: a search field, then every project as a group that opens in place, several at once, its tabs on an indent guide. A click on a project opens or closes its group, a double-click switches to it, and a tab of another project opens it (switching to it first); while searching, every project with a match opens. Each project shows its badge, its tab count and its agents' activity (a dot: accent while working, amber when one needs you), and a tab's icon takes the same colors; the shown tab is raised with an accent marker on the guide. Right-click a tab for its menu (pin/unpin, rename, close; in the sidebar Move up / Move down are also there; it opens on any tab, including ones not loaded yet and tabs of other projects, without loading them: pin, move and close work there, rename needs the tab loaded), drag it to reorder, double-click an agent tab to rename it; pinned tabs stay at the top with a pin. Select several tabs with ⌘-click on macOS or Ctrl-click on Windows/Linux (toggles the tab) and Shift-click (selects the range from the last clicked tab, over the tabs the sidebar search leaves visible; a modified double-click never renames); the selected tabs are highlighted, and right-clicking one of them opens a multi-tab menu with **Pin/Unpin** and **Close** that acts on the whole selection. Drag a workspace row by its name to reorder the projects; the current project, open menus, badge picker, rename field, closed-tab history and saved selections all move with it. Right-click empty space in the sidebar or on the title-bar tab strip for New workspace, Horizontal / Vertical tabs and, with vertical tabs, **Compact sidebar**. **Agent** and **Terminal** at the bottom open a tab in the current project.
Each project's badge shows its initials or an icon you choose, in a color from the current theme. Click the workspace chip in the title bar to switch or search workspaces, or choose **Horizontal tabs** or **Vertical tabs**. With many workspaces it lists the eight you used last (the current one always), in the sidebar's order; **Search workspaces…** finds the rest. The chip stays in the same place in both modes. Right-click a project's badge (in a sidebar row or on the title bar's workspace chip) to open its menu: **Rename** edits the name in place, **Badge…** opens the picker of 32 icons and theme colors, **New agent tab**, **New terminal tab** and **New canvas tab** open a tab in that project, **New tower tab** opens Gentle Tower there (or shows it if it is already open), **New workspace** opens the palette on Workspaces (as above), and **Delete** removes the project (unavailable when it is the only one). With none chosen, the name picks a theme color, so badges follow every theme. The choice is saved with the project.

</details>

---

### `gsd` and the folder explorer (⌘O) — Open any folder, fast

`gsd` in a terminal opens the folder you're in as a workspace, like `gs` opens Gentle Shell there; `gsd <folder>` opens that folder. To add a tab instead, type `gsd t` for a terminal or `gsd a` for an agent. Both use the current folder’s workspace, creating it with just that tab if needed. They start Desktop if it isn’t running and wait until the tab opens, so your shell receives any error. To open a folder literally named `t`, `a`, or `workspace`, use `gsd ./t`, `gsd ./a`, or `gsd ./workspace`.

In the app, ⌘O (Ctrl+O elsewhere) opens an explorer in the style of [oil.nvim](https://github.com/stevearc/oil.nvim) to pick a folder from the keyboard and open Gentle Shell in it.

<details>
<summary><kbd>More</kbd> <strong>The <code>gsd</code> command and the explorer's keys</strong></summary>

<br>

With the app already running, `gsd` switches the window to that workspace (creating it, with an agent tab) instead of starting a second app, and returns to your prompt at once. The Windows installer puts `gsd` on your user PATH (the uninstaller takes it off); elsewhere, or for a build from source, ⌘K → **Install `gsd` command** writes it to `~/.local/bin` (macOS, Linux) or adds it to your user PATH (Windows). On Windows `gsd` is a `.cmd`: it runs from cmd and PowerShell, not Git Bash. Launching the app itself (Start menu, Finder, Dock) still restores the last workspace, or opens the folder explorer when there is none.

The explorer starts at the focused pane's folder and lists one folder at a time, folders first, git repositories marked `repo`: ↵ or → enters a folder (↵ on a file opens it), `-`, ← or ⌫ goes to the parent and selects the folder you came from, `~` goes home, and typing filters (start with `.` for dotfiles). Type or paste an absolute path instead and ↵ goes there (a file shows selected in its folder): `C:\…` or `\\server\share\…` on Windows, `/…` elsewhere. With agents running in WSL, the explorer starts in that distro's home and browses its tree as Linux paths (`Ubuntu › home › me`), the way an editor attached to WSL does: `~` is the distro's home, a typed `/home/me/project` is in the distro, and the header's **Windows** button crosses to Windows folders (the distro's button comes back). Click a segment of the path to jump there. ⌘↵ (Ctrl+↵ elsewhere) opens the selected folder (or the one shown, when a file is selected) as a workspace with an agent tab, the same as `gsd <folder>`; **Open Gentle Shell here** opens the folder shown; ⌥↵ (Alt+↵) also opens a terminal tab there. A folder that already has a workspace switches to it, however it was reached (symlink, `..`, drive-letter case). It is also in ⌘K and the workspace switcher as **Browse folders**. On the folder it opens on, while nothing is typed, the folders you last opened or closed as workspaces (the last ten, deleted workspaces included) come first under **Recent**: ⌘↵ opens one, ↵ browses into it. A folder gone from disk isn't listed, and comes back if it does.

</details>

---

### Terminal panes — Your login shell, in a real PTY

Your login shell in a real PTY (alacritty_terminal) with the Gentleman colors; ⌘⇧T opens a terminal tab.

⌘C copies the terminal's selection and ⌘V pastes (bracketed when the program asks for it). On Windows and Linux that is Ctrl+Shift+C / Ctrl+Shift+V, or Ctrl+Insert / Shift+Insert, and on Windows a plain Ctrl+V pastes too; on Linux Ctrl+V stays the shell's. Ctrl+C is never Copy in a terminal, even with text selected elsewhere in the window: it always reaches the shell.

Ctrl+C still interrupts, and pressed twice within 700 ms at an idle prompt it also closes the pane, as ⌘W does: the first press shows "Press ⌃C again to close" in the pane's corner while the second would close it. Nothing running is ever closed on: a press that stops a command (`sleep 30`) never arms the close, any other key in between starts over, and holding the key doesn't count. The idle check asks the system: on macOS and Linux the shell must own the terminal's foreground and still be the shell (not `exec`'d into `tmux` or an editor; background jobs `&` don't count, as for ⌘W); on Windows it must have no child processes. A terminal on another backend (WSL, a command) can't be checked from here, so there Ctrl+C only interrupts.

On Windows and Linux a focused terminal also receives the app's Ctrl+T, Ctrl+W, Ctrl+B, Ctrl+K, Ctrl+O, Ctrl+Q, Ctrl+[ and Ctrl+] chords, the control keys a shell or Vim relies on; outside a terminal those keys keep their command, and inside one the Shift chords (Ctrl+Shift+T, Ctrl+Shift+W…) still work, and F6 / Shift+F6 move to the next / previous pane. Ctrl+1…9 also stay with the shell (Ctrl+2…8 are terminal control codes, Ctrl+6 is Vim's alternate buffer), so the tab chords work everywhere except a focused terminal. Alt+1…9 stay with the shell too (its digit argument in readline or Emacs), so the workspace N chords also work everywhere except a focused terminal. The next / previous workspace and agent chords (Ctrl+Alt+Page Down / Up, Ctrl+Shift+Page Down / Up) stay the app's inside a terminal. On Windows, AltGr characters (`@`, `#`, `[`, `€`… on Spanish or German layouts) are typed into the terminal as text.

To keep Ctrl for terminals and the composer altogether, **Configuration → Keyboard → Command key** (Linux only) switches the app's own shortcuts from Ctrl (the default) to Super, the Windows key: Super takes Ctrl's place in each of them (Super+K opens the palette, Super+W closes the pane, Super+Shift+T opens a terminal tab), and Ctrl+letter then reaches a terminal or the composer untouched. The change applies at once, without a restart, and is saved in the app's settings. A chord the desktop keeps for Super stays on Ctrl, because the desktop acts on it before the app sees it; the setting lists them for the desktop in use (GNOME: Super alone, Super+L, Super+A, Super+V, Super+Tab, Super+1…9…; KDE Plasma: Meta+W, Meta+E, Meta+T…; any other desktop: both lists), and Keyboard › Shortcuts shows each shortcut's keys in use. Hints and tooltips name the key chosen. Editing keys inside a view (Copy, Paste, Undo, Save, Select all in the file tree, the editor and a canvas) stay on Ctrl, as in any Linux editor. On Windows the setting is not offered and the app's shortcuts stay on Ctrl: Windows keeps Win with any letter or digit for itself (Win+L, Win+D, Win+E, Win+K, Win+1…), so Super could only take a scattered few of them. On macOS ⌘ is the command key and nothing changes.

---

### Files sidebar (⌘B) — Files, changes and branches beside the agent

Drag its inner edge to resize it (same limits as the vertical sidebar) and double-click the edge to reset it. Dragging only changes the width; use ⌘B (or the title-bar button) to hide and show it. The width is remembered.

Files, Changes and Branches tabs. The tree respects `.gitignore` (⋯ → Show Ignored Files lists the rest dimmed), navigates with the arrow keys, and has New File / New Folder buttons with inline naming. The Files tree and the Changes list are keyboard-navigable: ↑/↓ and Enter in both, ←/→ to fold in the tree, Space to stage or unstage in Changes; enabling **Configuration → Keyboard → Vim keys** adds `j`/`k`, `gg`/`G`, `h`/`l` and `o` in the tree and `j`/`k`, `gg`/`G`, `s`/`u` and `d` in Changes. The ⋯ menu also opens the workspace folder in any code editor installed on macOS, Windows or Linux (VS Code, Insiders, Cursor, Windsurf, Kiro, VSCodium, Zed, Sublime Text, Xcode, Visual Studio, Android Studio, IntelliJ IDEA, WebStorm, PyCharm, GoLand, RustRover, CLion, PhpStorm, Rider, Nova, BBEdit), found in the usual install folders, JetBrains Toolbox, Flatpak, Snap or the PATH.

The open tab names itself; a **Search files** field under the tabs opens the file finder, and in a repository a footer shows the branch (a click opens Branches) and what has changed (`±3`, or *clean*; a click opens Changes).

<details>
<summary><kbd>More</kbd> <strong>Tree, editors, changes, branches and file viewer</strong></summary>

**Show Ignored Files** applies to all open trees, is used by newly opened trees, and is remembered for future launches.

<br>

Right-click a row for Open, Open to the Side (⌘↵), Open in New Tab (⌥⌘↵), Open with Default App, Insert Path into the agent prompt (⌥↵), Copy Path (⌥⌘C) / Relative Path (⌥⇧⌘C), Reveal in Finder (⌥⌘R), Rename (F2), Duplicate, Cut / Copy / Paste (⌘X / ⌘C / ⌘V) and Move to Trash (⌘⌫). A click on a file opens it in the tab's preview pane (a pane too small to split opens it as a tab); clicking another file swaps it in place, and the ✕ at the right of the file header closes the pane (asking first when it has unsaved edits). Files open in a syntax-highlighted editor: ⌘S saves atomically, a dot marks unsaved edits, outside writes reload a clean buffer and ask (Reload / Keep mine) when you have unsaved edits, and closing a pane or tab with unsaved edits asks first. Markdown files open rendered, with an Edit · Split · Preview toggle in the file header; the preview follows unsaved edits live (relative images load from the file's folder) and the last choice is remembered for the session. ` ```mermaid ` blocks are drawn as diagrams in the app's light or dark theme, natively, without a browser, by a diagram renderer the app downloads the first time you ask for it (merman's CLI, ~20 MB, not part of the app); until then the preview shows them as source and offers the download. One that can't be drawn stays as source with the reason under it. A link to another Markdown file opens it in the same pane; other local files open in their default app. YAML front matter shows as a block at the top. Changes open as a read-only diff against HEAD, with a Split · Unified toggle in the file header. Files over 8 MB and diffs over 4 MB (lockfiles, generated files, data fixtures) show a notice with **Load anyway**, which reads and prepares them off the UI thread; content over 8 MB shows without syntax colors (a muted *Plain text* chip in the header says so), and nothing over 64 MB loads. **Changes** (after Tern): a commit box on top (the summary, with ✨ to have Gentle Shell write the message, and an optional description that grows as you write) whose button names what it commits (*Commit 2 files*, ⌘↵) or why it can't yet (*Nothing staged*), and whose menu holds Commit & Push, Amend last commit (the button then reads *Amend last commit*) and Generate message; ⌘↵ with an empty summary writes the message first. With nothing to commit the box steps aside, and **Amend last commit** under *Working tree clean* brings it back with the last commit's message. Under it, Staged, Unstaged and Untracked groups, in that order, each with its count: Staged stays when empty, quiet, with a *Stage files to commit them* hint; the others show only with files (grouped by folder with a folder tree per group, or as a list; the choice is remembered). The Staged header holds the list / by-folder switch and Stash at its end. Each file shows its type icon, name, folder, line counts and status letter (A, M, D, R, `?` untracked, `U` conflict); hovering a row, or moving the keyboard cursor onto it, swaps the line counts for Discard and Stage / Unstage, and hovering a group's header shows Stage all / Unstage all. Right-click a file for Open file, Stage / Unstage and Discard changes…; a click on a group's header folds it (until the app closes). "Generate message" asks your Gentle Shell (`--print --no-session --no-tools`) for a Conventional Commits message from the staged diff. A clean working tree with stashes offers **Show stashes**, which opens Branches with the Stashes section unfolded (clearing its filter). **Branches**: filterable branches, remotes, tags, stashes (apply / pop / drop; the Stashes section stays with 0 when there are none), worktrees and submodules; click a branch to check it out; the footer shows upstream and ↑ahead ↓behind. A branch checked out in another worktree shows that worktree's folder instead, and a click (or choosing it in ⌘K → Branches) opens an agent tab there rather than failing to switch. Worktrees lists every other worktree of the repository, the main one included (marked *main worktree*), from the main checkout or a linked one; Gentle Shell's review candidate views (`<git-common-dir>/gentle-ai/candidate-views/`) stay out. Each row shows the end of its folder's path (hover for all of it) and its *missing*, *prunable* and *locked* chips. Click one to open an agent tab in it; right-click to remove it: the dialog says how many modified and untracked files make git refuse, which ignored files (`.env`, `node_modules/`…) are deleted with the folder, and which open tabs work in it. Those tabs close first, asking as any close does about agents at work; cancelling there keeps the worktree. A worktree whose folder is gone opens no tab and says so; its menu forgets just that one. A locked worktree's menu shows the lock's reason and unlocks it. Right-click a branch → New worktree, or type a new branch name in the filter → New worktree “name” (from HEAD); either way it goes in `<repo>.worktrees/<branch>` next to the repository and opens an agent tab there.

**Review** (after Tern): the composer's `±` button (shown while the repository has changes) or `/gentle:changes` opens a review over the window: the selected file's diff on the left (Unified at first; Split · Unified and a wrap button in its header: Split wraps each side to its half until you turn wrapping off and scroll sideways), and the same Changes list, staging and commit box on the right. Clicking another file swaps the diff; it reloads when files come or go, and shows *Working tree clean* when nothing is left. "Open file" on a change closes the review and opens the file; Esc or the ✕ closes it.

</details>

---

### Git — The repository as a graph, and what you do with it

A pane beside your work (like a file preview: it splits the largest pane or takes the place of the tab's preview pane, and is restored with the workspace; ⌘K → Git, or the graph button in the sidebar's Branches tab) with the commits as a graph: each merged branch in its own colored lane, forking out of the merge and joining where it started, labeled with its name; branches, remote branches and tags as chips (✓ on HEAD's branch, a globe when the remote has it there too); HEAD as a ring and uncommitted changes as a dashed one above it. The toolbar fetches, pulls (fast-forward if possible, fast-forward only or rebase), pushes, makes a branch at HEAD, stashes, jumps to HEAD and filters the loaded commits.

<details>
<summary><kbd>More</kbd> <strong>Lanes, commits and actions</strong></summary>

<br>

Rows show the refs, the subject (merged-in commits dimmed), the author's picture (from GitHub or Gravatar, kept on disk; their initials until it arrives or when there is none) and name (a dot marks a co-author such as Claude), how long ago and the short SHA. Hover a row for its card: author and co-authors, full subject, hash, files changed with +/−, when and on which branch. The branch picker shows HEAD, every branch at once (All branches) or any local branch without checking it out; the first 200 commits load, and "Earlier history" loads 200 more. The filter keeps commits whose subject, author or refs contain the text, or whose hash starts with it. Pull and Push show how far HEAD is behind and ahead of its upstream; a branch without one is published on push.

Under the list, an activity strip shows a year as a grid of days, a column per week, shaded like GitHub's contribution graph; hover a day for its count. **This repo** counts the repository's commits on every branch (merges aside); **GitHub** shows your contribution calendar as your GitHub profile does (every repository, pull requests, issues and reviews). A narrow pane shows the most recent weeks that fit.

Click a commit for its details under the list: the whole message and the files it changed with +/−; click a file to open what that commit did to it, in a diff pane. Right-click a commit to copy its SHA or message, switch to a branch on it, check it out, start a branch or a tag there, cherry-pick it, revert it, reset the current branch to it (keeping the changes, or discarding them after a confirmation), edit HEAD's message, push or delete its tags, or open an agent tab that explains it. Names and messages are asked for in a bar under the toolbar (↵ confirms, Esc cancels). When a merge, rebase, cherry-pick or revert stops on a conflict, a banner says so with Continue and Abort. ⋯ also adds a remote, runs Git LFS checkout, pull, push and prune (when Git LFS is installed), opens a terminal in the repository or the repository in a code editor. Every action runs git where the folder's agents run, and the footer says what it's doing, then how it went (git's own message when it fails).

</details>

---

### Command palette (⌘K) — Every command, one keystroke away

Categories: All, Commands, Workspaces, Tabs (every tab of every workspace, by title or workspace), Files, Branches. Includes every Gentle Shell slash command and skill. ↑↓ move, ↵ runs, Tab or ←→ (while the search is empty) switch category, Esc closes. Gentle Shell commands whose screen only exists in the terminal open the app's own: `/gentle:usage` and `/gentle:stats` open Usage (Subscription / Local stats), `/gentle:agents` the Agents window and `/gentle:jobs` its Jobs tab, `/gentle:profiles` (no arguments) Profiles, `/gentle:commands` ⌘K, `/gentle:changes` Review. Shortcuts and the leader key are yours to change: **Open keymap file** edits `keymap.json` and **Reload keymap** applies it without restarting (see [Keymap file](integrations.md#keymap-file-sharedkeymaprs-gentle_corekeymap)); both also appear in **Configuration → Keyboard**, which shows the file's path and lists every action with its keys: search it, **Change** an action's keys by pressing the new ones (it tells you what those keys run now before saving), **Reset** it to its defaults or **Unbind** it; each change is written to `keymap.json` and applies at once. Below that list, a searchable reference shows the default shortcuts grouped by area, as the app binds them before `keymap.json` changes them. Opened with the keyboard on a browser card (the card or its page), it lists that card's **Maximize**, **Restore**, **Hide** and **Close browser card** first, whichever apply.

Each skill row, here and in the composer's `/` list, says where the skill comes from, as Gentle Shell reports it: the package it was installed from (`npm:pi-btw`, `git:github.com/owner/repo`) or the skills folder holding it (`~/.agents/skills`), with its scope (user or project), or the package a launch option loaded it from (`gentle-pi · loaded at launch`, Gentle Shell's own skills). A backend that does not report it shows **unknown source**; the app never guesses from the name. Long sources are shortened; hover for the whole text.

<details>
<summary><kbd>More</kbd> <strong>Categories and Gentle Shell commands</strong></summary>

<br>

`/gentle:customize` opens Configuration, `/history` searches the current tab's prompt history, `/gentle:persona` and `/gentle:status` open the corresponding settings, and bare permission and review-mode commands open their existing chips. Explicit RPC arguments keep their backend semantics. `/gentle:music` opens the existing native player (or its installation settings); explicit controls and mood text use the same gentle-stream client. Commands without a native implementation or RPC support are visible but disabled with a SOON label in both command menus. Internal transport commands and the terminal-only `/gentle:guide` and `/gentle:panel` are hidden. Double-click an agent tab to rename its session.

</details>

---

### Sessions (⌘⇧O) — Pick up any conversation

Resume previous conversations for this project or any project; sessions from another project open in a new tab. Hover a row to rename it (✎, Enter saves, Esc cancels) or move it to the Trash (after a confirmation that names it); both work like the terminal's `/resume`, so Gentle Shell sees the same names and sessions. A session open in a tab, or running in another Gentle Shell, is not deleted until that tab or Gentle Shell is closed. ⌘N (Ctrl+N elsewhere) or the palette's **New session** starts a new session in a new agent tab of the same workspace, as ⌘T does, and never replaces the conversation you are in; the screen's **New session** button and `/new` start one in the active tab. With a Gentle Shell newer than 4.8 (its `main`), the active agent tab's Shell lists them itself (`list_sessions`, 50 at a time with **Load older sessions**) and opens one by id in that tab (`switch_session`); 4.8 and older keep reading the session files.

---

### Instances — What agents open, out of your way

What agents open (dev-server pages, `gentle-open`, the design canvas, emulators and simulators they boot) never pops up over your work: a circle in the title bar counts them, its badge colored by the one that most needs a look (red error, gold booting or waiting, green ready).

<details>
<summary><kbd>More</kbd> <strong>The instance tray</strong></summary>

<br>

Click it for the list: each row shows the device or page, the agent tab that opened it, its status and, for devices, the last command the agent ran on it (`adb shell input tap …`, `simctl openurl …`, `maestro test …`). Click a row to open its card, the eye to show or hide it, ⏻ to stop a device or × to close a page; Hide all puts every card back. A hidden page has no web view (and no web process) until you open it, and loads afresh then.

</details>

---

### Notifications (🔔) — One inbox for extension notices

Extension notices go to a notification center instead of piling up as toasts; only a failure the extension cannot get past still toasts (and stays here too). Warnings and informational messages reach neither a toast nor the bell: what a running command reports stays in its result card, and a usage limit in its chip. The badge counts unread notices, repeats from the same session collapse into `×N` (the same message from two sessions stays two entries), and clicking a notice jumps to the session that raised it, across workspaces and tabs. A notice whose pane was closed, or whose pane now shows another session (after `/new`, `/clone` or opening a saved session there), says so on its row and when clicked instead of opening something else.

### System monitor — CPU, GPU and RAM at a glance

A small chip in the title bar, right before the bell, shows how much of this computer's CPU, GPU and RAM is in use now, as three percentages (`CPU  12% · GPU  25% · RAM  61%`), refreshed every 2 seconds. It shows current values only: no history, chart or setting. One sampler serves every window and reads the machine off the UI thread. CPU shows `–` until its second sample (its usage is the change between two); RAM is used over total memory. The GPU is the busiest GPU when there are several. On macOS it comes from IOKit (the `IOAccelerator` entries' `Device Utilization %`). On Windows it comes from the performance counters Task Manager uses (`\GPU Engine(*)\Utilization Percentage`: each engine summed across processes, then each GPU's busiest engine); a reading gives a value only when at least a second separates it from the previous one, so the first GPU value comes from the second sample, about 2 seconds after start. If those counters can't be opened, or once open a read of them fails, the app prints one line to standard error saying so (for a failing read, only the first failure of the session). On Linux, AMD cards report `gpu_busy_percent` in sysfs, NVIDIA GPUs come from `nvidia-smi` (when it's installed; a run is stopped after 3 seconds, and after three failed runs in a row it isn't run again until the app restarts), and Intel cards (`i915`, `xe`) have no such number, so it's an estimate: the share of time since the previous sample their GTs weren't idle in their power-saving state. That estimate can overstate the load (a GPU that is awake with nothing to do counts as busy), shows from the second sample on, and is left out where the GPU's power saving is off, since it would always read 100%: on `i915` when the driver reports RC6 off (`rc6_enable`); on `xe`, which reports no such switch, each GT shows a value only once its idle counter has moved at least once since the app started. So an `xe` GPU fully busy from the start shows no GPU value until it idles once, and one whose power saving is turned off later can read 100%. A GPU that has gone to sleep (runtime-suspended) counts as 0% and isn't touched, so the monitor doesn't wake a laptop's discrete GPU; `nvidia-smi` doesn't run while an NVIDIA GPU sleeps. That check needs the NVIDIA GPU's DRM entry, which exists only with the `nvidia-drm` module loaded; without it `nvidia-smi` runs every 2 seconds and may wake a sleeping NVIDIA GPU. An awake GPU whose last reading was 0% and whose runtime power management is on (`device/power/control` is `auto`) isn't read again (nor `nvidia-smi` run, when every NVIDIA GPU is in that state) until more than its `autosuspend_delay_ms` plus one second has passed, so the reads don't keep it from suspending. Meanwhile it keeps showing 0%. Samples are a little more than 2 seconds apart, so with the common 5-second delay an idle GPU is read about every 6 seconds (every third sample) instead of every 2, and load that starts in that time shows up only at the next read. A GPU configured with a very long delay keeps showing 0% for that long after it turns busy, because reading it sooner would keep it from ever suspending. A busy GPU, one with `control` set to `on`, or one with a negative or unreadable delay is still read every 2 seconds. Whether those reads really kept a GPU awake is inferred from how the kernel behaves; it hasn't been confirmed on hardware. Where the GPU can't be read (another driver, no counters, no `nvidia-smi`) the chip leaves the GPU out and keeps CPU and RAM; the app prints one line to standard error, once, for a card whose driver it can't read and when it gives up on `nvidia-smi`. Its digits are monospaced, so the title bar doesn't shift as values change.

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="the-conversation"></a>

## The conversation

### Start screen — The rose, written in

Gentle Shell's rose and pixel wordmark, written in like the terminal intro. It follows `banner.json` (`showRose`, `showTextLogo`, `color`).

---

### Conversation — Streaming answers and live tool cards

Streaming Markdown, collapsible thinking, and tool cards (`Edit path +12 −3`, `Bash …`) with live output. ` ```mermaid ` blocks in an answer are drawn as diagrams (with the same on-demand diagram renderer as the file preview; until it is installed, the block shows as code with an Install button under it). A subagent run's line opens the Agents panel on that helper. Helper answers (`gentle-agents.result`) appear as Markdown cards titled with the agent and its status; background job notices show their label, exit code and output tail; Gentle Shell's review preflight, exploration budget and verification reminders get named cards.

<details>
<summary><kbd>More</kbd> <strong>Cards, copy and the message rail</strong></summary>

<br>

A slash command's text output appears as one result card. Hover an answer, or a message you sent, for Copy; the text of both can also be selected with the mouse and copied with ⌘C (Ctrl+C or Ctrl+Insert elsewhere), even while you type in the prompt, or with Copy when you right-click a selection in an answer; a toast says it reached the clipboard. Right-click a link in an answer for **Copy link address**, which copies where it points rather than its label, without opening it; a click still opens it. When the conversation is longer than the pane, a rail on the right edge (on the left, as a ruler of fine ticks, while the task list shows as a Panel) marks every message you sent, placed by the heights it has seen (rows not shown yet count as the average), and shows a scroll thumb while you scroll or point at it (the one you are reading highlighted, its first line on hover); click a mark to glide to it, and a ↓ button glides back to the latest output. Both hide when everything fits.

</details>

---

### Composer — Steer, stop and run commands

Enter sends; while the agent runs, Enter steers it and ⌘. (Ctrl+. elsewhere), the Stop button or Esc twice stops it ("stopping…" shows until the turn ends; the conversation and your draft stay). Messages you queued while it ran (several are joined, a blank line apart): Esc twice sends them as your next message once it has stopped; ⌘. and the Stop button put them back in the composer, ahead of your draft, unsent, as they do when the stop fails. The first Esc only shows "Press Esc again to stop" above the composer, and a second within 700 ms stops; any other key, holding the key or letting the 700 ms pass starts over. Esc closes what is open first (the `/` menu, the model picker, the Agents panel, a dialog, an expanded surface) and that press never arms the stop, and an Esc right after one that closed something doesn't stop. `!cmd` / `!!cmd` run shell commands; the Stop button, Esc twice and ⌘. stop a running one too (`abort_bash`). Type `@` in a sentence to find files under the tab's working folder. Use ↑/↓ to highlight a file and Tab or Enter to insert its relative `@path` without sending. When typing a path directly, Tab also completes directory prefixes (for example, `@sr` → `@src/`). To attach a tile instead, drag the file onto the tab.

Ctrl+C also stops a running turn or `!command` at once, as ⌘. does, and never sends anything to the agent; pressed twice within 700 ms while the agent is idle it closes the pane, as ⌘W and a terminal's double Ctrl+C do: the first press shows "Press ⌃C again to close" above the composer. A press that stops something never arms the close, any other key in between starts over, holding the key doesn't count, and closing still asks first when the agent waits for your answer. Off macOS, where Ctrl+C also copies, it copies while text is selected (in the composer, a dialog's field, the prompt history or model search, or the conversation) and only counts as a press otherwise; there Ctrl+Insert and Shift+Insert also copy and paste in text fields, and never count as a press.

`/` lists commands. Use ↑/↓ to highlight one. Tab completes its name without running it; Enter on a screen command such as `/gentle:profiles` opens the screen immediately. Enter on a skill inserts its reference in the theme's accent color and leaves the cursor ready for instructions; nothing is sent until you submit the prompt. Esc dismisses the list. When the app matches a live skill expansion to a command sent while idle, the skill body starts collapsed and your instructions remain visible. Click the name to show or hide the body. Copy and live recall use the original command. Resumed, queued, pasted and otherwise unconfirmed messages are treated as ordinary text. The commands include Pi's built-ins: `/compact [what to keep]`, `/name <title>`, `/copy`, `/export [path]` (HTML) and `/reload` (restarts the backend and resumes the conversation). Pi's own screens open natively, from the composer or ⌘K: `/resume` opens Sessions for the tab's folder, to go back to an earlier conversation; `/session` shows this conversation's information and statistics; `/fork` picks one of your earlier messages to fork from; `/model` and `/thinking` open their pickers; `/settings` opens Configuration, `/hotkeys` its Keyboard page and `/changelog` the release notes; `/login` and `/logout` open Providers; `/bug` prepares a bug report you copy and file yourself.

↑ on the composer's first line brings back the prompts you sent before, newest first, as in Gentle Shell's terminal (a resumed conversation's prompts included); ↓ on its last line walks back to the newest and then to what you were writing. A recalled prompt is only put in the composer, never sent. Inside a multi-line prompt the arrows move the cursor as usual, and while attachments or long pastes are in the composer they stay out of it.

The composer comes in five input styles, in **Configuration → Appearance → Composer**, for every tab at once: **Card** (a floating card with its controls inside, folder and branch below), **Bar** (docked across the pane on a hairline: flat model and effort chips, the folder and branch in one row under the text, a ↵ keycap or a **Stop · esc** button at its end), **Prompt** (a framed `❯` line in the code font over a terminal status strip along the pane's bottom edge: the rose, model, effort, folder, branch, cost and `↵ send` / `esc stop` in segments), **Pill** (one rounded pill with attach, text and send on the same line) and **Soft** (a soft rounded box: the text on top, then a row with a round **+**, the model and a filled send button; folder and branch below).

Beside it, **Conversation width** keeps the conversation and the composer in a centered **Reading** column (the default) or lets them take the **Full** pane, less a small margin: opening a side panel narrows them and closing it gives the room back; the text size stays the same. Saved as `chatWidth`.

On **Configuration → Appearance → Workspace** these choices, the task list's looks below and the window's **Tabs** and **Navigator style** are drawn as small miniatures in the active theme, so you compare them without leaving Configuration: each input style as a composer at the foot of a conversation, each width and each task list in a miniature agent pane with the composer you use, tabs and navigator as a miniature window like the layout presets. The chosen one is raised and checked; a click applies another, and so does Enter or Space after the arrows move the focus through them (the focused tile shows a petal outline). The line under a group describes the option under the pointer or the focus, with **Click or Enter to apply** until it's chosen. The setting written is the same as before. In a narrower Configuration the grids first show fewer per row (5 → 3 input styles, 4 → 2 task lists), then turn back into the plain segmented controls, with a note to widen Configuration; widening brings the miniatures back, and nothing saved changes.

<details>
<summary><kbd>More</kbd> <strong>Slash commands, context and effort</strong></summary>

<br>

Click the context percentage to compact now or turn auto-compaction on or off. For reasoning models, the effort chip (the level's icon and name) opens a slider in Gentle Shell's rose gradient with one stop per level the model accepts (`get_available_thinking_levels`: off … high, and xhigh / max where supported): click, drag or pick a label; the card says what the level costs, and the icon follows the level (moon, feather, leaf, lightbulb, atom, bolt, flame; never a brain, which is Engram's). Every level plays its own surge over the window, and each one builds on the level below until max: minimal and low send a pixel comet along a quarter and half of the window's edge; medium runs the whole lap and the edge flares; high adds energy spiralling into a glowing core while the window trembles; xhigh trembles harder and hatches the core with a flash, a shockwave and a shower of sparks; max (about 4 seconds) goes all the way: one last jolt and Gentle Shell's pixel rose bursts out with a rebound. Off plays nothing. Shows model, effort, plan usage (a chip after the effort picker), context %, cost, the ODD phase (`✿ exploring…`), extension statuses, queued messages and running jobs.

Under the slider, **Thinking in the chat** shows or hides the model's thinking in every tab, live and finished (while it thinks, the answer shows Working… instead); it only changes what you see, never the effort the model gets. Saved in the app's `settings.json` (`hideThinking`).

</details>

---

### Attachments — Files, images and long pastes

Attach files and images with 📎, by pasting (screenshots or copied files), by dragging them from the sidebar's file tree, or by dropping them anywhere on the agent tab: while a file is dragged over it, the tab veils itself (inbox icon and "Drop files here"). Images go to the agent with the prompt: PNG, JPEG, GIF and WebP as they are; BMP and TIFF (what Windows' Snipping Tool and Print Screen copy) are converted to PNG. Any other file goes by path, and the agent reads it with its own tools. Folders are refused.

<details>
<summary><kbd>More</kbd> <strong>Formats, file tiles and paste chips</strong></summary>

<br>

Attaching types nothing into the composer: each attachment waits as a tile, and every tile in a strip is the same size, images and files alike, on the same rows. An image is a numbered thumbnail (`#1`, `#2`… in the order they are sent, so you can write "in image 2"); a file is a tile with its glyph and its extension in short caps (`PDF`, `TXT`), its name along the bottom (a long one is cut in the middle, so the extension stays readable) and its path and size on hover. Remove either with its ×. Attaching the same file twice keeps one tile. Images over 20 MB are refused. A file dragged from Finder or from the sidebar's file tree can be let go anywhere on the agent tab — the veil says so — and a drag that ends somewhere else, or a cancelled one, attaches nothing. Files are not uploaded: the prompt names them after your text (`Attached files:` and one path per line), relative to the agent's folder when inside it and absolute otherwise, and as the agent's backend reads them (in WSL, `C:\Users\x\a.pdf` is `/mnt/c/Users/x/a.pdf`). In the conversation the sent message shows each file as the same kind of tile as the images beside it (its glyph, its extension in short caps, its name; the whole path on hover), so the `Attached files:` list stays between you and the agent and out of the bubble's text — copying the message, the scroll rail's preview and the session's title show only what you typed, and ↑ recalls it the same way. A file you delete after attaching it stops the send, with a warning naming it (checked off the interface thread, so a mount that stops answering doesn't freeze the window), and a path whose own line in that list would carry a control character or a Unicode line break (or one that isn't valid UTF-8) can't go in it, so it is refused when you attach it: a folder above the file with one of those isn't a problem, since the list names the file relative to the agent's folder. Models without image input refuse images, and `!cmd` shell commands refuse any attachment, with a warning. Messages sent before this change still show their `[Image #N]` as 🖼 `#N`. A long paste (6 lines or more, or 800 characters or more) doesn't flood the composer: it becomes a 📄 `#N` chip where it was pasted and a card showing the start of the text, `#N` and its line count. Remove the card or delete the chip to drop it; the agent receives the full text in its place. In the conversation, a long message you sent shows its first lines and "N more lines" to unfold it.

</details>

---

### Session chips — What the session tracks, above the composer

As in Tern, what a session tracks sits in chips over the composer instead of a side panel, so every pane keeps its full width: **Helpers 1/3** (each subagent's status, task and last step, with a button to the full Agents window; click a helper to see its activity, in the docked Agents panel when it is open, else in the Agents window's Activity tab), background **Jobs** right after it while the session has any (the label is how many run, in accent while one does; the card lists them newest first with their status (running, done, or failed with its exit code) and how long they ran; click one to open its output in the Agents window's Jobs tab) and extension widgets. Both cards also take ↑/↓ and Enter. The row only spells out what needs you: extension statuses fold into one ⓘ (their text in its tooltip), plan limits show once one runs high, and Normal permissions and Review on are an icon each (any other mode keeps its name and tint). A context ring in the composer shows usage; hover for an overview or click for details and compaction controls. Under the composer, the folder shows by name (the full path in its tooltip), and what the session spent opens the last response's tokens; the key hints show until the first message.

<details>
<summary><kbd>More</kbd> <strong>Jobs, helpers and the Todos island</strong></summary>

<br>

Click a chip for its card. The task list is a Dynamic-Island-style pill at the top of the conversation: when a session has tasks, **Todos 2/7** appears there with a small progress equalizer. Click it to unfold the task list downward over the conversation, then click again to fold it; the list shows each task's status (done, in progress, pending, blocked, dropped) and note. It floats over the chat, so the conversation never moves, and nothing is added around the composer. While a generative UI surface is expanded the island steps aside, and Esc takes you back to the conversation.

**Configuration → Appearance → Language** picks the language of the app's own text, saved as `interfaceLanguage`: **English** (the default) and **Español**, each named in its own language. English is also the fallback, so a text a language is missing is drawn in English instead of being left blank. The choice covers the app's own menus, settings, buttons, tooltips and status messages; the language you write to agents in does not change. This first release brings the setting and the localization layer, and the screens are translated area by area, so expect English around the translated text until they land.

**Configuration → Appearance → Task list** chooses where the list shows (saved as `todoStyle`): **Island** (the default, above); **Chip**, beside the model and effort, whose card opens above the composer; **Line**, a progress line along the conversation's top edge, one segment per task colored by status, with the current task under it, which unfolds the list below; **Panel**, a column beside the conversation, always open, that also lists the session's helpers (subagents) and background jobs, whose chips over the composer step aside while it shows; each is a card, a long task list folds what is done into one row and shows the open tasks, helpers and jobs show four each, with **Show all** or **Show N more** for the rest, and a click on a helper opens its activity (in the docked Agents panel when it is open, as the Helpers card does) and a click on a job its output in the Agents window's Jobs tab (an island where the pane can't spare 292 px next to a 480 px conversation); **Card**, a card above the composer with the current task and its neighbours and **+N more** for the rest; **Corner**, a small widget with a progress ring, the current task and the next one, which unfolds on a click and moves to the nearest corner when dragged (saved as `todoCorner`); and **Drawer**, a ring by Engram and the review that pops when a task finishes and breathes amber while one is blocked, and raises the list from behind the composer, its rows rising one after another. In every look a task that finishes draws its check in and strikes its title from left to right. Two switches go with it: **Progress on tab** (`todoTabProgress`) puts a progress ring on the agent's tab in the title bar, the sidebar and the icon rail, its tooltip listing the tasks; **Task notices** (`todoToasts`) shows a notice when a task finishes, and one that stays when a task blocks; a click on it takes you to that agent (its workspace, tab and pane, even from another workspace) and leaves the list as it was. A click on any other notice an agent raises takes you to that agent too.

</details>

---

### Changed in this session — The files this session touched

A chip over the composer, with a Gentle Shell newer than 4.8.0: the files the agent's session changed (its repository and its helpers' worktrees) with `+`/`−` counts; click one for its diff in the app's diff viewer. Refreshed at each turn end. Files › Changes stays the repository's own Git view. Hidden on 4.8.0.

---

### Sounds — Gentle Shell's tones, when you want them

App tabs follow Gentle Shell's `notifications.json` (the file `/gentle:customize` edits in the terminal; Configuration › Notifications). Off by default. When on, a finished turn, a question for you, or context ≥ 90% plays Gentle Shell's tones (macOS `afplay`, Windows PowerShell `SoundPlayer`, Linux `paplay` / `pw-play` / `aplay` when installed, otherwise silent) and bounces the Dock or flashes the taskbar while the app is in the background.

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="generative-ui"></a>

## Generative UI

### Diagrams — Plan a system on a live canvas

Not only a chat: when you plan an architecture, a data flow or anything with many interacting parts, the agent can show an interactive diagram right in the conversation (its `gentle_ui` tool, from a Pi extension the app ships and loads into every agent tab). It is drawn in the style of Eraser's diagrams: each part tinted in its own color with an icon badge, groups as colored containers with a label tag, and right-angled connections with rounded corners; the agent picks a color (blue, green, yellow, red, purple, teal, pink, gold, gray) and an icon per part, or each kind brings its own, all in your theme's tones.

<details>
<summary><kbd>More</kbd> <strong>Canvas, editing and layout</strong></summary>

<br>

Services, databases, queues, caches, clients and external systems in groups, with sync, async, data and dependency connections, laid out automatically with few crossings, on a React Flow–style canvas: dotted grid, node cards with handles, flowing async and data edges, zoom controls with a lock and a minimap. Pan, zoom (⌘/Ctrl-scroll, pinch, + − fit), select a part for its details, shift-drag to select several, drag nodes (into or out of groups), double-click to rename, drag from a handle to connect, edit a node's kind, status, group, tech and description, create, rename and ungroup groups, flip the direction, delete, add nodes, undo and redo; your edits pile up as "N changes" until you Send to agent (with an optional note), and the agent sees them as a list ("moved Cache next to API", "connected API → Queue") with the full diagram. If the agent can't take them (it changed the diagram meanwhile), the card says why and keeps them for Retry. "Ask about this" puts the selected part in the composer, and Expand gives the diagram the conversation's whole space. When the agent updates it, the changes ease in and your view stays where you left it.

</details>

---

### Tables, forms, checklists, boards and charts — Native panels when text isn't enough

The same `gentle_ui` tool shows native panels when they fit better than a diagram: a table you sort, filter, select rows in and (when the agent allows it) edit, whose long text wraps whole once you expand it; a form whose answers go to the agent at once when you submit, then stay read-only until it asks again; a checklist you check off, rename, add to, indent and reorder by dragging; a kanban board whose cards you drag between columns, add and edit; and bar, line, area, pie, donut and scatter charts with values on hover and "Ask about this" on a click.

<details>
<summary><kbd>More</kbd> <strong>What each panel does</strong></summary>

<br>

Edits pile up as "N changes" until you Send to agent and, like the diagram's, stay for Retry if the agent can't take them; everything animates gently and stays still with reduced motion.

</details>

---

### Run plans, subagent boards and live panels — Panels that drive the agent

Panels can drive the agent and stay current. Turn a checklist into a run plan: skip or reorder steps, press Run or Run next, and the agent does the next step and reports each one back (running, done, failed). Drag a card into a board's "start" column and the agent dispatches a subagent for it; the card then shows that subagent's live status, step and cost, with Stop.

<details>
<summary><kbd>More</kbd> <strong>Run plans, boards and live data</strong></summary>

<br>

Tables, charts and checklists can be live, filled by the app from the session's jobs, subagents or todo list, the folder's git status or log, or a command the agent proposes (it runs only after you allow it on the card, every few seconds while the card is on screen); "Live · updated 5 s ago" with Pause. The Todos island can show the agent's todo list as a checklist.

</details>

---

### Change review — Accept or reject each hunk

Before writing a large or risky change (or every change, when you ask for review mode), the agent can show it as a review (`gentle_ui` kind `review`): its files and hunks in the app's diff viewer, with syntax colors. Accept, reject or comment each hunk (or a whole file, or everything) by clicking or with j/k, a/r, c; "5 of 9 hunks decided" tracks it, and Send decisions tells the agent exactly which hunks to apply and which comments to address.

<details>
<summary><kbd>More</kbd> <strong>How a review works</strong></summary>

<br>

The agent writes only what you accepted and the card then marks those hunks Applied. It can also wait for your decisions within the same turn.

</details>

---

### Sequence diagrams, data models, state machines and timelines — Four more kinds on the canvas

Four more `gentle_ui` kinds on the diagram's canvas (pan, zoom, fit, minimap): sequence diagrams whose participants and messages you reorder by dragging, add messages to by dragging from one lifeline to another and retype (sync, async, return); data models (ERD) the agent derives from your migrations or ORM models, with keys, crow's-foot relations you draw by dragging between columns, and tables you move, rename and add columns to; state machines with the current state highlighted, edited like a diagram; and Gantt timelines with a date axis and a today line, whose bars you drag to move or resize, link into dependencies and see the critical path and late tasks of.

<details>
<summary><kbd>More</kbd> <strong>What each kind does</strong></summary>

<br>

Edits go to the agent like the panels'.

</details>

---

### HTML pages — Custom visuals, sandboxed

For a custom interactive visual (a simulation, a calculator, a quick prototype) the agent can write a page (`gentle_ui` kind `html`). It appears as a card in the conversation; Open runs it in place of the conversation, themed like the app, in an isolated web view: no network unless the agent declares the origins (the card says which), no access to your files or the app.

<details>
<summary><kbd>More</kbd> <strong>Isolation and messaging</strong></summary>

<br>

What you do there can message the agent, share context it reads on its next turn, or ask to open a link (you confirm; it opens in the in-app browser). The page speaks the MCP Apps protocol, so it also works in other MCP Apps hosts.

</details>

---

### Code links, pinning, export and templates — From the panel back to the code

Items the agent shows that are code (diagram nodes, data-model tables, table rows, checklist items, kanban cards) link to it: click `file.rs:42` to open it in the file viewer at that line, or right-click to open it in your editor; missing files show muted.

<details>
<summary><kbd>More</kbd> <strong>Links, pinning, export and templates</strong></summary>

<br>

Pin any surface to a side panel of the tab so it stays in sight while you scroll, with the agent's updates arriving live (several pinned show as tabs, and they come back when you reopen the conversation). Export a diagram as Mermaid or SVG, a sequence diagram, data model, state machine or timeline as Mermaid, a table as Markdown or CSV, a checklist or board as Markdown, a chart as PNG or CSV, a form's answers as JSON, a page as HTML or a change review as a patch: copy it, save it (into the project's `docs/` by default) or ask the agent to add it to the docs. Save any surface as a template and insert it into another conversation with `/ui-template`.

</details>

---

### Agent UI setting — When the agent reaches for a panel

The agent reaches for these surfaces on its own when one clearly beats a text answer (Proactive, the default): a diagram when it explains or proposes a system with four or more interacting parts, a run-plan checklist for a plan of four or more steps it will carry out, a table to compare three or more options, one form when it needs two or more decisions from you, a chart for numbers, a review before multi-file or risky edits, and sequence diagrams, data models, state machines and timelines where they fit.

<details>
<summary><kbd>More</kbd> <strong>Proactive, When asked and Off</strong></summary>

<br>

Never for short answers, small edits or when you want text only; an open surface is updated rather than shown again, and at most one new one per reply. Configuration → Agent UI switches between Proactive, **When asked** (only when you ask for one) and **Off** (the agent has no `gentle_ui` tool; surfaces already shown stay and Insert UI template still works). Every open tab follows a change from its next turn; saved in the app's `settings.json` (`genuiMode`).

</details>

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="agents-and-control"></a>

## Agents and control

### Agents (⌘⇧A) — Every helper, live

Gentle Agents helpers: status, last step and the thread (Activity tab). With Gentle Shell 4.8+ the list comes from its Desktop channel (`list_subagents` and live `agents_update`), with each helper's model, tokens and cost, and **Stop** cancels it host-side (`cancel_subagent`); the thread, prompt and live progress still come from Shell's `gentle-agents` activity widget, joined by task id.

The activity rail's **Agents** tool docks the same list in the right sidebar, beside Files and Engram: a live header (`N active · N done` and what they spent) and one row per helper of the shown tab's agent (status, agent and label, `model · effort`, tokens, cost, time). Click a row to read that helper's activity right there; the arrow goes back to the list.

<details>
<summary><kbd>More</kbd> <strong>Desktop channel, jobs and background subagents</strong></summary>

<br>

With an older Shell the list falls back to that widget alone (time, turns, tools) and "Ask to stop", which asks el Gentleman to run `subagent_cancel`. The Jobs tab lists every background job, newest first, with a cancel button on running ones when Shell offers `cancel_job`. Configuration → Background subagents (Off / On) runs Gentle Shell's own `/gentle:background-subagents enable|disable` in the active agent tab: with it on, helpers start in the background and their answers arrive when they finish. The row shows which source decides (project file, global file, `GENTLE_PI_BACKGROUND_SUBAGENTS`, default), in the shell's order.

</details>

---

### Profiles — Model and effort per agent

`/gentle:profiles` rebuilt: profiles, per-agent model, effort and Fast tier. Supports Use in this session, Make default, Publish and Clear binding. With Gentle Shell 4.8+ every edit is a `set_config` through its Desktop channel, guarded by the store's revision (a concurrent change is re-read, never overwritten), and Make default / Use in this session run Shell's own `apply_profile`, showing its confirmation exactly; an older Shell keeps the direct file writes.

<details>
<summary><kbd>More</kbd> <strong>Editing, pickers and import/export</strong></summary>

<br>

A route's model picker searches by name, id or provider (every word must match: `bridge opus`), groups models by provider, and takes ↑/↓, Enter and Esc; a custom model id is the last row. Both the route and composer pickers follow the terminal selector's order: the session's current model first, then the default if available, then the rest by provider name (an approximation of the terminal's locale-aware comparison), preserving catalog order within each provider. Profiles takes the list and its order when the screen opens, so a default that arrives later shows there after reopening it. The default comes from the tab's Gentle Shell (5.0.0+) via `list_agent_definitions` and reflects the agent home's settings, not a project `.pi/settings.json` override. Older backends, or backends that don't return a usable default, skip that entry in the ordering. The effort menu opens in the same style. ⬇ / ⬆ next to the profile list import and export one profile in Gentle Shell's export format (`gentle-pi.agent_model_profile`): export suggests `profiles.export.json` in the config home, the file `/gentle:profiles import` reads in a terminal; importing a name that exists asks before replacing it.

A profile Gentle Shell binds to a Claude account in `claude-profile-accounts.json` shows "Claude: <account>" under its name ("not configured" when the file has no such account), and Configuration › Claude bridge lists the accounts with the profiles bound to each. Only the account names are read, never the tokens; Usage and the plan-limits chip still show one Claude plan, since Gentle Shell doesn't say which account a window belongs to.

</details>

---

### Permissions — Normal, Auto, YOLO or Super YOLO

Normal / Auto / YOLO / Super YOLO picker. With Gentle Shell 4.8+ the live mode and the default come from Shell (`get_permission_mode`), and the choice applies to the live session through `set_permission_mode` (and is saved as the default), with no restart; an older Shell gets the previous behavior: the app reads and saves `permission-mode.json` and starts a new session.

<details>
<summary><kbd>More</kbd> <strong>Live modes and older Shells</strong></summary>

<br>

With a Gentle Shell newer than 4.8.0, a mode changed in the terminal (`/gentle:mode`, `/gentle:yolo`) moves the chip too, and an edit to the profiles made outside the app (an editor, `/gentle:profiles`) reaches an open Profiles screen.

</details>

---

### Review mode — Receipt-driven development, one click away

Beside the permission chip, with a Gentle Shell newer than 4.8.0: "Review on / off" for receipt-driven development, what decides it (the default, this repository, or machine-wide), and Turn on / Turn off for this repository or for all of them. Gentle Shell's own confirmation is shown as sent and nothing changes until you approve it. Hidden on 4.8.0 or without `gentle-ai`.

---

### Where agents run — WSL2, a Linux VM or a container

Configuration → General → **Where agents run** keeps the app as the native frontend and runs your agents, terminals, git and Setup elsewhere: on **WSL** (Windows: pick a distro; the ones with `gentle-shell` are marked, and the default one that has it is suggested) or through a **Command** that reaches another environment (OrbStack `orb -m dev --`, Lima `limactl shell dev`, a container `docker exec -i dev`). A project opened from `\\wsl.localhost\<distro>\` always runs in that distro. Setup checks Node.js, Gentle Shell and your providers there and opens a terminal there to fix what's missing; signing in to a provider is `/login` in that terminal. Engram, Maestro, Gentle Tower and the music player install and run there too. In WSL, Configuration, sessions and usage read the distro's own Gentle Shell home. Open agent tabs stay where they started.

---

### Providers (🔑) — Sign in once, from the app

Sign in with a subscription (Claude Pro/Max, ChatGPT, Copilot, …) or an API key (DeepSeek, OpenAI, Gemini, …), or sign out. It runs Pi's own `ModelRuntime.login` through a small Node helper, and Pi writes `auth.json` as `/login` does.

<details>
<summary><kbd>More</kbd> <strong>How sign-in works</strong></summary>

<br>

A running backend only reads credentials when it starts, so signing in or out restarts the open agent tabs and resumes their conversations (a tab mid-turn waits for the turn to end); the model picker then lists that provider's models.

</details>

---

### Usage & stats — Subscription windows and local cost

Subscription windows and local token/cost stats, in place of `/gentle:usage` and `/gentle:stats`. With Gentle Shell 4.8+ the windows come from Shell itself (`get/refresh_subscription_usage` and `rate_limit` events), Claude's 5h/7d included; an older Shell keeps the app's own ChatGPT/Codex and NaN requests. The providers the agent tab's session spends from (its model's, and the ones its profile routes agents to) come first, marked "in use". In the composer, right after the effort picker, a plan-limits chip shows the current model provider's windows in a popover — the plan in the header with a text "See all →" opening this screen, one row per window ordered shortest first (5-hour reads "5-hour limit", a week "Weekly · all models"), with the local reset clock ("resets at 5:30 p.m." today, "resets Sun 6:00 a.m." later), the percent and a thin bar — asked for once the session has a model and hidden while the session reports no limits (on an older Shell the legacy limit chips keep the numbers, and the popover would say "Plan limits need a Gentle Shell newer than 4.8.0" instead). When the profile routes agents to several providers, the chip shows the most pressing one with `+N` and its popover lists every provider with its most-used window, most pressing first.

<details>
<summary><kbd>More</kbd> <strong>Where the numbers come from</strong></summary>

<br>

With a Shell newer than 4.8 (its `main`), Local stats come from Shell's own `/gentle:stats` aggregation (`get_usage_stats`: totals, models, projects, daily tokens); 4.8 and older keep the app's scan of the session files.

</details>

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="build-test-and-preview"></a>

## Build, test and preview

### Gentle Design — The design canvas, in a floating card

Use **Zoom browser** in a page’s header, or press your configured leader then `z` with the header focused. **Restore** or the same shortcut returns a docked page to its slot, a floating page to its frame, or a browser pane to its split, without reloading the page.

When Gentle Shell's design canvas opens (`/gentle:design`, or the model's `gentle_design` tool), it waits in the title bar's instance tray (see Instances); open it from there and it shows in a floating browser card, bottom-right by default: drag its header to move it, any edge or corner to resize it, double-click the header or use the button to maximize it. A maximized card shows **Restore** in its header; that button, Esc or another double-click puts it back where it was. Esc works with the keyboard on the card or in its page, but the page gets it first: an Esc the site uses (to close its own menu or dialog) stays there. The header's − hides the card in the instance tray, and its ✕ (last in the header) closes it, page and all, like ✕ in the tray. With the keyboard on a card, ⌘K also offers **Maximize**, **Restore**, **Hide** and **Close browser card**.

<details>
<summary><kbd>More</kbd> <strong>The card and its web view</strong></summary>

<br>

The page stays live while you resize, and the card lifts while you drag it. The canvas reloads itself as artboards change, so the card follows the design live; comments and Implement on the canvas go back to the conversation as usual. Reload, open in your browser and hide are in its header; it closes when the canvas stops. The page is the system's web view: WKWebView on macOS, WebView2 on Windows (in a popup that follows the window, since GPUI draws above child windows; rounded on Windows 11), WebKitGTK on Linux under X11. Wayland has no child windows, so on a Wayland session the app's window runs on XWayland (GNOME, KDE and most compositors provide it) and the page embeds as on X11. Terminals and agents keep the Wayland session; a browser the app has to start runs on XWayland too. Where the compositor scales X11 apps itself (GNOME by default), fractional scaling (125%, 150%) can look soft: GNOME's `xwayland-native-scaling` experimental feature and KDE's "Legacy applications: Apply scaling themselves" avoid it. Input methods (IBus, Fcitx) reach the window through XIM. To keep the window on Wayland, start the app with `GENTLE_SHELL_GPUI_WAYLAND=1`: the card then says it needs X11 and the canvas stays in your browser, as on a Wayland session without XWayland. The app opens the canvas itself, in its card or, when pages open in your browser (Configuration › Devices › Browser), in the browser you chose (again each time the agent opens it after you closed its tab), so agent tabs ask Gentle Shell not to open a browser tab of its own; Gentle Shell 5.0.0 and older still open one, since they have no such setting. The choice applies to agent tabs started after it. The embedded page draws above the app's own menus, so it hides while a screen (palette, settings, …) is open.

</details>

---

### Web apps — Dev servers in the in-app browser

The in-app browser is not only for Gentle Design. `gentle-open <url>` is a shim installed at startup on the PATH the agents receive, so the model can open any http(s) page from its shell tool; the app forwards it to the running window through the single-instance server and keeps it in the instance tray.

<details>
<summary><kbd>More</kbd> <strong><code>gentle-open</code>, loopback URLs and cards</strong></summary>

<br>

A loopback dev-server URL printed by a shell tool (`http://localhost:5173`, `127.0.0.1`, `[::1]`) goes to the tray too. `/web <url>` from the composer shows the card at once. **Each different URL gets its own card**; the same URL reuses it. Web and device cards tile side by side (the hybrid web + mobile case), and the design canvas keeps its own card too. Public URLs need the explicit tool.

To reorder pages in the browser dock, drag the grip at the left of a card’s header onto another card’s header. The page moves to that spot without reloading. The Pages tray stays in creation order.

</details>

**Agents drive pages too**, like Tern's browser: `gentle-browser` (and the `browser` tool every agent gets) opens a named page in a card, reads it as an outline with refs, clicks, fills, types, presses keys, waits for text, runs JavaScript and takes screenshots that show in the conversation. The card says when an agent is driving it; **Take over** hands it back. Its profile button picks where the page keeps cookies and sign-ins: Shared (yours), the repository, Agent (the default for pages agents open), Private, or a profile you name; **Clear website data…** signs a profile out.

**And desktop apps**: `gentle-screen` (and the `screen` tool) launches an app an agent built, lists its windows, takes screenshots that show in the conversation, and clicks, types, presses keys and scrolls in it, so the agent checks its own work. Input only reaches apps `gentle-screen launch` started (and their child processes), never one you're using. macOS asks once to let Gentle Shell record the screen and control the computer (Accessibility); Linux needs X11 (or XWayland).

---

### Devices — Simulators and emulators inside the app

iOS simulators and Android emulators inside the app, live and touchable, as tabs in a device panel docked at the right (or floating; a button switches). Configuration → Devices: **Use devices** installs Expo's device hub (the one T3 Code uses) into the app's folder; the panel's + lists every simulator and emulator and boots the one you pick headless, with its screen streamed live and touch, keyboard and hardware buttons.

<details>
<summary><kbd>More</kbd> <strong>Device hub, agents and the panel</strong></summary>

<br>

**Agents can use devices** gives new agent sessions `gentle-device` (open a device in the panel) and `agent-device` (launch apps, tap, type, take screenshots), and tells them to use only those, so a device never opens in a separate Simulator or emulator window. A device an agent starts with its own `simctl boot` or `emulator -avd` still opens in the panel. Every agent is also told to open web pages with `gentle-open`, in the app's browser. The ⏻ in the panel header shuts down the device you're looking at; closing its tab leaves it running (agents may still use it). Devices the app booted are shut down when it quits. Needs Node 22.12+; iOS needs Apple silicon and Xcode; Android needs the SDK and, for emulator video, ffmpeg (the section offers the install command).

</details>

---

### UI testing (Maestro) — Maestro, installed and connected for you

Settings → UI testing · Maestro shows what is installed (CLI, Java, whether the agent has the tools) and does everything from there: Install (or Connect to the agent when Maestro is already there), Test connection (starts the server the way the agent would: `maestro: connected, 10 tools`), Disconnect, Remove (disconnects and deletes the Maestro and Java the app installed; your own installs stay), with a live log.

<details>
<summary><kbd>More</kbd> <strong>Install, connect and remove</strong></summary>

<br>

Connecting or disconnecting reloads open tabs once their turn ends, so the agent picks the change up. The app puts a Java runtime (Temurin 21 JRE from Adoptium, only when there is no Java 17+) and the Maestro CLI (GitHub release, ~350 MB) in its own toolchain folder, both checksum-verified and without `sudo`, on macOS, Linux and Windows. Then it runs `gentle-shell mcp add maestro`, so the agent gets Maestro's tools (`mcp__maestro__*`) in new sessions (or after `/reload`): `list_devices`, `take_screenshot`, `inspect_screen` and `run` (Maestro commands and flows: launch apps, tap, type, swipe, assert), on Android emulators, iOS simulators and web pages (a Chromium Maestro manages; web support is beta in Maestro). The `maestro` command is also on the agent's shell PATH.

</details>

---

### Architecture docs (⌘K) — Docs as code, kept current

One screen for documentation as code in the workspace's `docs/`: ADRs, C4 diagrams, data model, states, flows, runbooks and more, written and kept current by the agent through the [`architecture-docs` skill](https://github.com/ismaelosuna7824/gentle-architecture-docs).

<details>
<summary><kbd>More</kbd> <strong>The architecture-docs skill</strong></summary>

<br>

It installs what is missing (the skill into Gentle Shell, the diagram renderer into the app), starts agent tabs that document the project, a feature, a decision (ADR) or what the code changed, and lists every document as current, stale, unverified or with issues (the skill's `docs-check`), each opening on click.

</details>

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="make-it-yours"></a>

## Make it yours

### Configuration — Your Gentle Shell setup, in one place

Your existing Gentle Shell setup: home, models, profiles, sign-ins, permission mode, persona, MCP, packages (install and remove), the Claude bridge's plan when `pi-claude-bridge` is already installed (the app doesn't offer it otherwise), and the theme picker: Gentle Shell's themes, your Pi themes (`<agent dir>/themes/`), popular terminal schemes, the solid **Studio** and **Studio Light** (a sober, high-contrast pair whose panes stay opaque at any transparency, for a professional, glass-free look), the warm solid **Clay** and **Clay Light** (a calm, cream-and-graphite pair with a terracotta accent, also opaque at any transparency) and **OLED Black** (true black that stays solid at any transparency, so an OLED screen keeps those pixels off; soft pearl text and the Gentle rose), applied app-wide and to terminals, remembered across launches.

<details>
<summary><kbd>More</kbd> <strong>Themes, transparency, interface size and more</strong></summary>

<br>

Three sliders, 0–100% each, set the glass. **Transparency** (default 60%; 15% on Linux, where the desktop usually isn't blurred behind the window) sets how much of the blurred desktop, or the theme's own background, shows through the window, panes included, as in Tern. **Opacity** (default 0%) makes the areas that hold text (panes, sidebars, the composer, code, diffs, terminals) more solid on top of that: raise it if text is hard to read over a bright or busy desktop; at 100% every theme meets WCAG AA contrast (4.5:1 for text, 3:1 for hints, status colors and field borders) whatever is behind the window, and a too-dim theme color is brightened (or darkened) just enough to read on its glass. **Blur** (default 0%) softens the theme's background picture (blurred once, in the background; animated scenes are faded instead, and themes without a picture have nothing to blur). Menus, the palette and screens such as Profiles stay solid at any setting, and a theme can ask for fully solid surfaces itself (`"solid": true`, as Studio does) so Transparency and Opacity have no visible effect on it. **Interface size** (80–150%, default 100%, in 10% steps; ⌘= or ⌘+ bigger, ⌘- smaller, ⌘0 back to 100%, Ctrl on Windows and Linux, also in the app menu) scales text, spacing, the window chrome, screens and terminals in every window, remembered across launches (`interfaceScale` in the app's `settings.json`; a hand-set `1.25` matches a desktop scaled to 125% that the app doesn't see, as under WSLg). **Fonts** (Configuration › Appearance): pick the interface font, the code font (monospace text in the interface: paths, cards, the editor, diffs) and the terminal font from a searchable list of the fonts installed on your machine, with the monospace ones first for code and terminal. Code and terminal also get a size each (in px at 100 %, next to the picker); the interface text follows Interface size. With nothing chosen each keeps today's default, and the terminal follows the code font's family (not its size) unless you give it its own. The Reading Desk above the rows previews a family while you hover it or move to it with the arrow keys, without changing the app; a click or Enter applies it at once, a size applies on Enter or when you leave the field (Esc puts the old one back), and a toast lets you undo the change. Choices are remembered (`interfaceFont`, `codeFont`, `terminalFont`, `codeFontSize` and `terminalFontSize` in `settings.json`). For terminal icons, install a Nerd Font yourself (the app doesn't download one) and choose it as the terminal font. **Setup & requirements** is the first-run checklist, always here: the same checks, installs, terminal commands and sign-in. When a newer Gentle Shell is published, a card offers Update now (runs `gentle-shell upgrade`), Release notes and Skip this version. While it runs, the button shows a spinner and the elapsed time (`Updating… 1:42`, also on Update Pi), with a note that it can take several minutes and that open tabs restart when it ends. When the upgrade ends the card says how it went, from what the app actually runs afterwards: installed (open agent tabs restart on it and resume their conversations; a tab mid-turn switches when the turn ends), installed but an older launcher still comes first (with the command to remove it), or failed (with Gentle Shell's output). With a Gentle Shell newer than 4.8 (its `main`), the active agent tab's Shell answers whether there is one (`get_update_status`; the header's reload looks it up again), and also shows a newer Pi or `main` commit with the command to run, and marks packages with a newer version (**update**) with an **Update packages** button (`gentle-shell update --extensions`). Otherwise the check mirrors the launcher's own startup check: npm `gentle-pi/latest`, stable versions only, with the cache and the skipped version shared with the terminal in `~/.gentle-shell/config.json`; a "newer" answer holds for a day, a "nothing newer" is asked again after an hour, so a release shows the same day. When a newer **Engram** is out (its GitHub releases), a second card offers Update now (`brew upgrade` for Homebrew's Engram, else the release binary), Release notes and Skip this version. Agent tabs run Gentle Shell's self-contained install when there is one (`~/.gentle-shell/bin/gentle-shell`; `%LOCALAPPDATA%\gentle-shell\bin\gentle-shell.cmd` on Windows), which `gentle-shell upgrade` sets up since 4.7, ahead of an older global `gentle-pi` on your PATH; otherwise whichever `gentle-shell` is on your PATH, so updating outside the app works too.

**Gentle Shell updated outside the app** (`gentle-shell upgrade` in a terminal, gentle-ai's installer): new agent tabs start on it, and when the window comes to the front, and every minute while it is there, a notice names the version now installed and offers **Restart tabs** for the open tabs still on the previous one; they resume their conversations, and a tab mid-turn switches when the turn ends. Each installed version is offered once. Agents running in WSL, a VM or a container are asked again at most every 10 minutes.

**Typing kisses** (Configuration › Appearance): Auto, the default, lets the composer blow small pixel kisses and hearts from the caret as you type, none while the system asks to reduce motion; Off stops them for this app only (`composerParticles` in `settings.json`).

**Panel borders** (Configuration › Appearance): Neutral, the default, outlines panes, sidebars and docks with a thin light line over dark themes (dark over light ones), as in Tern. Theme uses the theme's border color instead, Custom a color you pick beside it, and Off separates them with space only (`panelBorders` and `panelBorderColor` in `settings.json`). A split's focused pane keeps its petal edge either way.

**Miniatures on every Appearance page.** As on Workspace, a visual choice is drawn so you compare it in place: in **Themes** each library theme is a small agent pane in that theme's own colors (its sky, for an animated theme) over its terminal colors, and each background **Fit** shows a picture covering, contained, centered or tiled; in **Visual effects** each **Panel borders** choice shows two panels with the edge it draws; in **Tool placement** each destination is a miniature window with its place lit and the tools placed there (still a drop target). In **Typography** the open font list draws every family in itself beside a short specimen, and each picker starts with a glyph in the family it uses. A click, or Enter after the arrows, applies a tile exactly as the plain control did; a narrower Configuration shows two per row, then today's controls with a note to widen it. Sliders, switches, Interface size, the Reading Desk, Decorations, Scene motion, Typing kisses, the background's Source and Position, each tool's placement buttons and Terminal (read only) keep their controls.

**About** (Configuration › About): the app's version and license, links to this repository and its issues, everyone who has committed to it, from [CREDITS.md](../CREDITS.md) (generated from the git history and built into the app, so no network call), and where the third-party licenses are.

</details>

---

### Animated theme backgrounds — Live scenes behind the glass

Like Claude Desktop's custom themes, or Wallpaper Engine: an app theme can put an animated scene behind the glass panes, over a sky gradient, an image (animated GIFs play) or a looping video. A scene is JavaScript run in a sandbox (embedded QuickJS: no files, network or timers; each frame is time-boxed and memory is capped), drawing pixels (shapes, text, glows, gradients) or ASCII cells and sprites. You can also put your own picture or video behind any theme.

<details>
<summary><kbd>More</kbd> <strong>Scenes, sandbox and sharing</strong></summary>

<br>

22 themes ship with scenes (Aurora, Petals, Rosefall and Rosefall Pink (falling rose petals), Heavy Rain Forest (a downpour in a misty rainforest), Tube Amp (a valve amplifier glowing in the dark), Context Rain (characters pile up as the shown conversation's context fills, and pour out when it is compacted; it reads `g.app`, see the GUIDE), EGDEV Pulso (an isometric city of tokens under a red cube), Panda (a panda waving from a bamboo grove) and Gentle Panda (the same panda in a Gentle hoodie with the rose, waving on a spring night in Japan, cherry trees in bloom, a torii, stone lanterns and Mount Fuji, in Gentle's colors), Gentle Panda Yozakura (that panda over a photo of Hirosaki Castle's moat at night, its water flowing and its cherry trees swaying; photo by 掬茶, CC BY-SA 4.0, see `crates/app/themes/examples/IMAGES.md`), and Moonlit, Koi Pond, Sakura Dusk, Neon Rain, Jellyfish, Lantern Night, Fireflies, Snow Cabin, Star Voyage, Honu Lagoon and Cloud Drift adapted from [claude-desktop-themes](https://github.com/0toshigami/claude-desktop-themes), MIT), whose live wallpapers also run unchanged. Ask any agent for one ("a theme with koi in a pond, in my colors"): every agent is pointed at `<data dir>/gentle-shell-gpui/themes/GUIDE.md` and writes the theme and its scene there; a failing scene leaves `scene-error.txt` with the error and line. Theme folders are watched, so new or edited themes appear within seconds. **Share** saves a theme as one `.gentletheme` file (scene and image inside); import one with **Import…**, a link, or by dropping it on Configuration › Appearance › Theme. Cost: a scene's script runs on its own thread and is held under 8% of one core (heavier scenes show fewer frames, down to one every 2 s); scenes move only while the window is in front and hold still with reduced motion. **Scene motion**: Smooth (default, up to 20 fps), Fluid (up to 60 fps), Calm (up to 12 fps), Still (no cost). Smooth and Fluid move a scene whose shapes stay the same from frame to frame between its frames, so its script computes at most 8 (Smooth) or 15 (Fluid) frames a second. At Smooth the app takes about 6–10% of one core on a 3440 × 1440 window with any built-in scene; Fluid uses more.

**Decorations** (Configuration › Appearance › Theme, for a theme with a backdrop): Hide drops the theme's sky, picture, scene and picture effects and keeps its colors; the scene stops, so it costs nothing. Show brings the same backdrop back. The choice applies to every theme and is kept across restarts (`themeDecorations` in `settings.json`).

**Your own background** (Configuration › Appearance › Themes › Background): Image or Video picks a file (PNG, JPEG, GIF, WebP; MP4, MOV, M4V, and WebM where the system decodes it), or drop one on the Themes page; Theme goes back to the theme's own. It shows behind any theme, with **Fit** (Cover, Contain, Center, Tile), a **Position** anchor, **Dim**, **Parallax** (the background drifts a little against the pointer for depth; 0 is off) and **Keep the theme's scene on top** (rain over your video, say). A video plays silently in a loop at the chosen **Speed**, follows the same rules as scenes (it rests behind other apps, after two minutes without input, with reduced motion or while saving power) and, with **Pause on battery**, holds its frame on battery. Videos are decoded by the system: AVFoundation on macOS, Media Foundation on Windows, GStreamer on Linux (with the codec's plugin installed, e.g. `gstreamer1.0-libav` for H.264). Saved as `customBackground` in `settings.json`. Themes can carry a video too (`video`, `fit`, `position`, `parallax`; see the GUIDE).

</details>

---

### Music (♪) — Endless music, composed live

Gentle Shell's `/gentle:music` player, gentle-stream, in the title bar: endless music composed live (lo-fi by default, plus ambient, jazz, synthwave, chiptune, rock and more). The app drives it through `gentle-stream ctl … --json` (gentle-stream#29); a player installed before that (Gentle Shell's own `/gentle:music` pin, as of 4.8.0) is shown in Configuration → Music as too old, and Install puts the current one in the app's own folder (uv, Python 3.13 and the player, about 150 MB; sampled instruments are an optional 120 MB).

<details>
<summary><kbd>More</kbd> <strong>The player and its install</strong></summary>

<br>

The ♪ button opens a small player: the piece and its key and tempo, a live rose spectrum, play/pause, next piece, volume, and a mood field ("rainy night in a small café", any language) that recomposes the music at the next bar. A mood is one call to Gentle Shell's default model (its tokens and cost show after). The music keeps playing with the player closed; quitting the app stops music the app started. macOS and Linux.

</details>

---

### Water reminder — Time for some water

From the moment the app opens, every so often (20 min to 2 hours, 1 hour by default) pixel water drops rain over the window, splash where they land and fill a glass on a card that says it's time for some water; then it all fades by itself.

<details>
<summary><kbd>More</kbd> <strong>Timing and settings</strong></summary>

<br>

On by default; Configuration → Water reminder turns it off, changes how often (it keeps counting from when the app opened) and has Show it now. Saved in the app's `settings.json` (`hydration`). With reduced motion only the card shows.

</details>

<p align="right"><a href="#top">Back to top ↑</a></p>

<p align="center">
  <img src="assets/brand/terminal-divider.svg" width="480" alt="">
</p>

<a id="known-gaps"></a>

## Known gaps

Known gaps and things not tested yet, so you know what to expect:

- **First release:** v0.1.0 is the first one, so the in-app updater (download, checksum, replace, restart) can only be tested end to end once v0.1.1 exists. The Windows and Linux builds first compile in that release's CI; they have only been type-checked on macOS.
- **Signing:** macOS builds are ad-hoc signed, not notarized, and Windows builds are unsigned, hence the first-launch warnings above.
- **Claude usage on older Shells:** before Gentle Shell 4.8, Usage & stats shows nothing for Claude through `pi-claude-bridge` (Shell kept those 5h/7d windows in its terminal UI); the app sees only the bridge's high-usage warnings (the composer's `7d 57%` chip).
- **Desktop channel, untested paths:** the screens were clicked through against a real Gentle Shell 4.8.0 (permissions live, jobs and helpers with cancel, profiles save / apply / Make default with Shell's confirmation, usage, design canvas, music via `ctl --json`), but not the fallback against a Shell older than 4.8 (covered only by unit tests), nor Claude's live 5h/7d windows (they arrive from response headers of a signed-in Claude session).
- **Commit message generation** has no timeout or cancel; if `gentle-shell` hangs, the spinner stays.
- **Symlinked folders:** a workspace opened through a symlink shows no change markers in the file tree (git reports the real path).
- **Submodules** in the Branches tab are shown but have no actions.
- **Hidden tabs** restored at launch are not built at all until they are first shown (no terminal, file read, canvas or agent view exists for them), and an agent's backend starts only then. Until shown they appear in the tab strip and sidebar with a title from what was saved (the file name, or the kind and folder); a tab whose file has since been deleted disappears the first time it is shown.
- **Tabs whose folder is gone** (a removed worktree, an unplugged drive) keep that folder. An agent tab says "Folder not found" with the path and starts nothing: its conversation resumes there once the folder is back (**Try again**), and never elsewhere; **New conversation in workspace** starts an empty one in the workspace folder, and **Close tab** closes it. A terminal, Git or Tower pane opens in the workspace folder instead, with a notice naming the missing one, and is still saved with its own.
- **Markdown preview:** `#anchor` links do nothing, and a link to another `.md` file replaces the pane with no way back (open the previous one from the file tree).
- **Visual checks:** several screens were only checked from code, not on screen: the chips' cards, the App section of Configuration, the update pill, the Background subagents switch, and the Changes / Branches tabs with real repositories.

<p align="right"><a href="#top">Back to top ↑</a></p>
