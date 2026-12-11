# Remote work

How Gentle Shell Desktop runs agents in a `gentle-shell-server` that outlives the app: on this computer for its local tabs, and on another machine (a build box, a cloud VM, a Linux PC with no one at it), or in another computer's open app. This page is the overview, with diagrams. The exact messages, files and edge cases are in [`integrations.md`](integrations.md#remote-access-featuresremote); how to try it without touching your real app is in [`development.md`](development.md#isolated-testing).

## Quick start: your phone in five minutes

Your phone talks to one machine, the **host**, which reaches every other machine for you. Pick an always-on one (a Linux mini PC, a home server, a Mac that stays awake); this computer works too, unless it runs Windows, which can't be the host ([why](#windows-a-machine-to-reach-not-one-to-rely-on-while-youre-away)).

1. **Tailscale everywhere.** Install [Tailscale](https://tailscale.com/download) on the host, on each machine with agents and on the phone, all signed in to your account. In the admin console, turn on MagicDNS and HTTPS certificates.
2. **The server on the host** (Gentle Shell installed and signed in there):
   ```sh
   curl -fsSL https://raw.githubusercontent.com/Gentleman-Programming/gentle-shell-gpui/main/packaging/server/install.sh | sh
   gentle-shell-server install --tailnet --web   # starts with the machine, reachable on the tailnet, phone access on
   ```
   On Linux, keep it running while you're logged out: `sudo loginctl enable-linger $USER`.
3. **Every other machine reachable**: in Gentle Shell Desktop, Configuration → Remote access → **Reachable from the tailnet**, or `gentle-shell-server install --tailnet` on a machine without the app.
4. **Make it the host**: Configuration → Remote access → Machines → **Add a machine** (`tailscale://<host>`), then **Make host** on its row, and switch **Phone access** on.
5. **Put it on HTTPS**: run, on the host, the command the page shows, `tailscale serve --bg http://127.0.0.1:47472/<secret>`; on a host without the app, `gentle-shell-server phone-url` prints it. If Tailscale answers *Access denied*, run `sudo tailscale set --operator=$USER` once and try again.
6. **On the phone**: once step 5's `tailscale serve` runs, open `https://<host>.<tailnet>.ts.net/`, add it to the home screen, and in the **Settings** tab → Notifications switch **Notify this phone** on and **Send a test**. Not the Tailnet card's `tailscale://<host>.<tailnet>.ts.net:47471`: that address is for Gentle Shell on your other devices, and a browser can't open it.

<table>
  <tr>
    <td align="center"><img src="images/phone-inbox.jpg" width="190" alt="Inbox by state across machines"><br><sub>Inbox: what needs you first</sub></td>
    <td align="center"><img src="images/phone-conversation.jpg" width="190" alt="A conversation with a diagram, the plan and the composer bar"><br><sub>A session, live</sub></td>
    <td align="center"><img src="images/phone-machines.jpg" width="190" alt="Machines and a new session in a folder"><br><sub>New session anywhere</sub></td>
    <td align="center"><img src="images/phone-stats.jpg" width="190" alt="Subscription usage per machine"><br><sub>What's left of your plans</sub></td>
  </tr>
</table>

### Let an agent set it up

Paste this into Gentle Shell (or any coding agent with a shell) on the computer you use every day. It sets everything up as described above, asks before anything that needs `sudo`, and never prints the secret path.

```text
Set up Gentle Shell's remote and phone access for me, following
https://github.com/Gentleman-Programming/gentle-shell-gpui/blob/main/docs/remote.md
(read "Quick start", "Make host", "Phone access" and "Setting up a server" first).

1. Ask me which machine should be the host (always on) and how you reach it
   (ssh user@host, or Tailscale SSH). Check that Tailscale is installed and signed
   in to my account on the host, on this computer and on my phone
   (`tailscale status`), with MagicDNS and HTTPS certificates on. Confirm the
   host's SSH key fingerprint with me the first time you connect.
2. On the host: check `gentle-shell --version` (installed and signed in; if not,
   stop and tell me). Install the server with packaging/server/install.sh, or, if
   that build lacks phone access (`gentle-shell-server --help` has no --web),
   build it from source: `cargo build --release --locked -p gentle-shell-server`
   and put the binary in ~/.local/bin. Then run
   `gentle-shell-server install --tailnet --web` and check the service is active.
   On Linux, if `loginctl show-user $USER -p Linger` says no, ask me to run
   `sudo loginctl enable-linger $USER`.
3. On every other machine with agents, this computer included, make the server
   reachable on the tailnet (`gentle-shell-server install --tailnet`, or
   Configuration → Remote access → Reachable from the tailnet in the app).
4. Make the host the host with the other machines in its list: ask me to click
   Make host in Configuration → Remote access → Machines, or do it over
   `gentle-shell-server stdio` on the host with the relay's `make_host` and
   `web` messages (docs/integrations.md, "Remote access"). Phone access must
   say it serves.
5. On the host run `tailscale serve --bg http://127.0.0.1:47472/<prefix>`, the
   prefix read from the server's state folder (`web-prefix`; on Linux
   ~/.local/state/gentle-shell-server, on macOS ~/Library/Application
   Support/gentle-shell-server). Never print the prefix. If it says
   "Access denied", ask me to run `sudo tailscale set --operator=$USER`.
6. Check from this computer that https://<host>.<tailnet>.ts.net/ answers 200,
   then tell me to open it on my phone, add it to the home screen and turn on
   Settings → Notifications → Notify this phone → Send a test.

Rules: never run sudo yourself (give me the exact command); don't change my
Tailscale access rules without asking; report each step's result briefly.
```

## This computer's agents

One server per account owns the agents, and the app is only a client: a local agent tab asks this computer's server to start its agent (`open`) and follows it (`attach`). The server finds `gentle-shell` itself and adds only what the tab gives it: variables from a fixed list (`relay::LAUNCH_ENV`: the Agent UI mode, where design pages open, the canvas, the app's instance record; never others such as `NODE_OPTIONS`), and the app's instructions, Pi extensions and toolchain folders, which only a client on this machine may send. Quitting or closing the window doesn't stop it; the next app start reattaches each saved tab to the same session. Closing a tab ends its agent: the server keeps it running hidden for 5 minutes first, so ⇧⌘T brings it back as it was. This machine's sessions list under Workspaces, each once: as its tab, or, with no tab (left running in background), detached under the workspace whose folder holds its own; Machines lists only the other machines and isn't shown when there are none.

```mermaid
sequenceDiagram
  participant Tab as Local tab
  participant App as App (machines.rs)
  participant Bridge as gentle-shell-server stdio<br/>(beside the app)
  participant Server as gentle-shell-server run
  participant Agent as gentle-shell --mode rpc
  App->>Bridge: spawn, hello (older server? stop_server, start ours)
  Bridge->>Server: local socket (starts it when none runs)
  Tab->>App: start: variables, the app's options, resume file
  App->>Server: open {cwd, launch, resume}
  Server->>Agent: spawn
  Server-->>App: opened {session}
  Tab->>Server: attach → snapshot, events
  Note over Tab,Server: Restart on a stopped tab whose session is still listed and not failed: attach again (fresh snapshot)
  Note over Tab,Server: /reload, a folder change, Restart of a failed session: restart {session, launch, resume}
  Note over Tab,Server: Tab closed: close {session, undo: 300}, hidden, it stops in 5 min unless ⇧⌘T attaches again
  Note over App,Agent: App quits: detach, the agent keeps running
```

- **Files, Git, Terminal and Browser** stay: the folder is on this computer. Only other machines' tabs are conversation-only.
- **Agent UI** events go through the server tagged per attachment (`reply`), like the Desktop channel: only the client that sent one gets its outcome.
- **Closing a tab** (×, ⌘W, the tab menu's Close) ends its agent without asking, even mid-turn: the server keeps it running, hidden from every list, for 5 minutes (`close` with `undo`), and ⇧⌘T reopens the tab on the same session, its conversation and work as they were. After that, ⇧⌘T resumes the conversation in a new agent, as for any ended session. A server whose `hello` doesn't say `"closeUndo": true` (one from before this) would stop the agent at once, so it gets no `close`: closing the tab only detaches, and the session lists detached.
- **Leave running in background** (the tab's menu) detaches instead: the agent goes on and lists as a detached session under the workspace whose folder holds its own (`gentle_core::remote_machines::place_sessions`; the deepest when workspaces nest), or, in no workspace's folder, under **Other folders** after the workspaces. Opening it gives a local tab attached to it again, in that workspace (one in no workspace's folder adds the workspace of its folder), and its × stops it at once. Deleting a workspace leaves its tabs' agents running the same way. Quitting (⌘Q, or closing the window) closes nothing: it says how many agents keep working there, and that closing their tabs stops them.
- **Without the server** a local tab runs no agent: never inside the app. With the server off, opening the app starts it (the `stdio` bridge starts it when none runs). When it can't be reached (none beside the app nor on the PATH, it doesn't answer within 15 s, or it refuses to start the agent) the tab shows why, with **Try again**, which asks the server again (`gentle_core::remote_machines::local_agent_error`). A missing server says how to get it: reinstall or update the app, whose installers put it beside the app; a development build names `cargo build -p gentle-shell-server`.
- **Versions:** an app newer than the running server stops it (its sessions come back, restored) and starts its own. The installers and the updater put the server beside the app.
- **WSL and containers** (the `wsl` and command backends) still run their agents from the app for now. Where they are headed: a WSL distro or a container is just another machine, reached by the same transport as SSH with another prefix (`wsl.exe -d <distro> -- gentle-shell-server stdio`, `docker exec -i <container> gentle-shell-server stdio`), listed under Machines with its own server inside, which outlives the app like any other host. Nothing here should assume a machine is reached only by SSH or Tailscale.

## The pieces

```mermaid
flowchart LR
  subgraph Mac["This computer: the app"]
    UI["Sidebar · Machines<br/>Palette · Workspaces<br/>Configuration · Remote access"]
    Tab["Remote tab<br/>SessionView + RemoteSession"]
    Machines["features/remote/machines.rs<br/>one connection per machine"]
    UI --> Machines
    Tab --> Machines
  end
  subgraph Box["Other machine"]
    SSHD["sshd"]
    Bridge["gentle-shell-server stdio<br/>(bridge)"]
    Server["gentle-shell-server run<br/>sessions, relay"]
    Agents["gentle-shell --mode rpc<br/>one per session"]
    TS["tailscaled"]
    SSHD --> Bridge --> Server
    Server --> Agents
    Server -. "tailscale whois" .-> TS
    Pair["pairing host (in the server)<br/>crates/server/src/pairing.rs"]
    Pair --> Server
  end
  Machines -- "ssh://user@host<br/>system ssh, BatchMode" --> SSHD
  Machines -- "tailscale://host<br/>TCP 47471 inside WireGuard" --> Server
  Machines -- "pairing link<br/>TLS, pinned key" --> Pair
```

| Piece | Where | What it does |
| --- | --- | --- |
| `gentle-shell-server` | `crates/server` | Runs agents with no window; they keep running while nobody is connected. One per account. No GPUI. |
| The relay messages | `crates/pi-rpc/src/remote/relay.rs` | The protocol the server speaks to every client, one JSON object per line. |
| Connections | `crates/pi-rpc/src/remote/{connection,ssh,tailnet}.rs` | One `Connection` over a TCP stream, a Unix socket, or `ssh`'s pipes, with or without TLS. |
| A tab following a session | `crates/pi-rpc/src/remote/session.rs` (`RemoteSession`) | Gives the tab the same records a local backend would. |
| The machines this computer reaches | `crates/app/src/features/remote/machines.rs` | Saves them (`machines.json`), keeps each connected, lists their sessions, opens and closes sessions. |
| The server's pairing host | `crates/server/src/pairing.rs` | Listens for paired devices (TLS, pinned keys, one-time codes) when Remote access is on; this machine's app sets it. A device that presents a code is added only once the owner confirms it on this machine. |
| Remote access settings | `crates/app/src/features/remote/mod.rs` | Sends the Host setting to this machine's server, asks it for pairing codes and devices, shows what it answers: the device asking to pair, with Confirm and Deny, and the tailnet address as a QR. |
| Addresses | `crates/core/src/remote_machines.rs` | Parses `ssh://` and `tailscale://`, pure and tested. |

## Three ways in

| Address | How it connects | Who gets in | Needs |
| --- | --- | --- | --- |
| `ssh://user@host` (or `user@host:2222`, or a `~/.ssh/config` alias) | The system `ssh -T -o BatchMode=yes … <destination> gentle-shell-server stdio` | Whoever `sshd` lets in with their keys | sshd on the machine; a key that logs in without a prompt |
| `tailscale://host` (MagicDNS name or tailnet address; port 47471 by default) | Plain TCP to a Tailscale address (`100.64.0.0/10`, `fd7a:115c:a1e0::/48` only), inside WireGuard | The Tailscale user who owns the machine, from an untagged device (or anyone Tailscale identifies, with `--tailnet-allow-identified`) | Tailscale on both machines, the server installed with `--tailnet` |
| A pairing link from another machine's server | TLS with that server's key pinned | Devices paired with that server | The server running there with Remote access on (set from that machine's app) |

### Pairing a device

```mermaid
sequenceDiagram
  participant Device as Device (phone, other computer)
  participant Host as gentle-shell-server (pairing host)
  participant App as App on the server's machine
  App->>Host: {"type":"pair","id":"p1","reach":"studio.local"}
  Host-->>App: {"type":"pairing","id":"p1","link":"gentle-shell://pair?…"}
  Device->>Host: TLS (host key pinned from the link), {"type":"pair","code":"…","name":"Phone"}
  Host-->>Device: {"type":"confirming","code":"123 456"}
  Host-->>App: {"type":"hosting",…,"request":{"name":"Phone","key":"…","code":"123 456"}}
  Note over Device,App: the owner checks the device shows 123 456
  App->>Host: {"type":"confirm","key":"…"} (or "deny")
  Host-->>Device: {"type":"paired"} (or "refused")
```

The link works once and for 10 minutes: the first device that presents it spends it, and then waits up to 2 minutes for the owner. Its code is six random digits the host sends it over the pinned connection, so only the device that asked can show it. Making the link, confirming, denying and revoking work only through the server's local endpoint (this machine's app); a paired device or a tailnet client asking gets "only a client on this machine may change how devices pair". Switching the host off or changing its address refuses a device still waiting.

### Over SSH

```mermaid
sequenceDiagram
  participant App as App (this computer)
  participant SSH as ssh / sshd
  participant Bridge as gentle-shell-server stdio
  participant Server as gentle-shell-server run
  App->>SSH: ssh -T -o BatchMode=yes user@host gentle-shell-server stdio
  SSH->>Bridge: runs it as that account
  Bridge->>Server: connects to server.sock (starts the server if none answers)
  App->>Server: {"type":"hello","version":1}
  Server-->>App: {"type":"hello","version":1,"server":"0.1.30","closeUndo":true,"exec":true,"engram":true,"files":true,"login":true,"terminalSessions":true}
  App->>Server: {"type":"list"}
  Server-->>App: {"type":"sessions","sessions":[…]}
```

Nothing listens on the network but sshd. The person's keys, agent, `~/.ssh/config` and `known_hosts` apply; batch mode means a login that would prompt fails with a reason instead. If the POSIX command can't run (a Windows host), the app tries `gentle-shell-server stdio` from the PATH and then the Windows install folder.

### Over Tailscale

```mermaid
sequenceDiagram
  participant App as App (this computer)
  participant Server as gentle-shell-server (--tailnet)
  participant TS as tailscaled (that machine)
  App->>Server: TCP to 100.x.y.z:47471
  Server->>TS: tailscale whois --json 100.a.b.c:port
  TS-->>Server: user, device, tags
  alt the machine's owner, untagged device
    App->>Server: hello
    Server-->>App: hello
  else anyone else
    Server-->>App: {"type":"refused","reason":"… is not this machine's owner in Tailscale"}
  end
```

The app only dials addresses in Tailscale's ranges, so a name that resolves elsewhere never gets the session. The server reads Tailscale through its CLI: `tailscale-rs` is unaudited, so there is no built-in Tailscale node and no Tailscale Serve.

The tailnet listener is switched on by `--tailnet` on the command line, or from the machine itself: Configuration → Remote access → Tailnet → **Reachable from the tailnet** sends `tailnet` to this machine's server, which starts or stops the listener at once with the same owner-only policy (a tagged machine refuses, saying why) and keeps the switch in `<server state>/tailnet.json`, so it listens again when it restarts. Switched off, whoever came in over the tailnet is let go. `--tailnet` still wins at start: a server started with it listens whatever the switch says, and `--tailnet=PORT` keeps its port in the switch, so turning it on later listens there. Switched on but unable to listen when the server starts (Tailscale not running yet), the server keeps trying in the background, every 5 s for 3 minutes and then every minute, until it listens or the switch is turned off; this machine's app shows why meanwhile.

Like `rex server tailscale pair`, the server's machine shows its tailnet address as a QR: while it listens there with MagicDNS on, the server puts `tailscale://<MagicDNS name>:<port>` (from `tailscale status`'s `Self.DNSName`) in the `hosting` it sends this machine's clients, and Configuration → Remote access shows it as a QR and text. It holds only the address, no code or key: the device that scans it must be on the same tailnet and signed in as the machine's owner, and adds it under Machines like a typed `tailscale://` address.

## Make host

One machine keeps the machine list every computer of the owner shares: the host. Any machine in Remote access → Machines whose server is reached as its owner (this machine, or one added by its SSH or tailnet address) offers **Make host**; a machine paired from a link doesn't (this computer is one of its paired devices there, which may not), nor does one whose server runs on Windows, which runs only while someone is signed in (its row says so).

```mermaid
sequenceDiagram
  participant App as App (any computer)
  participant New as Server made host
  participant Old as Previous host
  App->>New: {"type":"make_host","machines":[…]}
  New-->>App: {"type":"machines","host":true,…}
  App->>Old: {"type":"step_down","host":"ssh://me@vps"}
  Old-->>App: {"type":"machines","host":false,"hostMoved":"ssh://me@vps"}
  Note over App,New: from then on: machines / put_machines through the host
```

Make host sends the chosen machine's server this computer's list (`name`, `host`, `port`, `fingerprint`, as `machines.json` holds it); the server keeps it owner-only in `<server state>/machines.json` and says `"host": true` in its `hello`. The previous host, when there is one and it is connected, is told to step down: it forgets the list and answers where the host moved. The app remembers the host (`<remote>/machines-host`), reads the list from it each time it connects (`machines`) and sends it every add, rename or removal (`put_machines`); every client of the host hears the new list. `machines.json` stays as the copy read at start and used while the host is unreachable. A list from the host never replaces what changed here: the app keeps the host's list as it last heard it (`<remote>/machines-shared.json`), merges what it sends with what was added, renamed or removed here since, and sends the host the result when it differs; so a change made while the host was unreachable reaches it once it is back, and a machine removed on another computer goes from this one's list too. A computer that knows no host takes the one whose `hello` says it is, its own machines joining the host's list. Making this machine the host tells the previous host to step down only when this machine has a tailnet address the other computers reach it at; without one, the page says so. A previous host that refuses or can't be told to step down is named on the page too. A **Host** chip marks the host's row. While it is the host, the server keeps the other machines connected and serves the phone ([Phone access](#phone-access)); notifications come next (#362).

## Phone access

The host serves a web client for the phone: every machine of its list with its sessions by state, a session's conversation with its composer, Stop and its questions, and a new session in a folder picked there. The phone reaches it through `tailscale serve`, which puts HTTPS in front on the owner's tailnet; nothing new listens on the network.

```mermaid
flowchart LR
  Phone -->|HTTPS, tailnet| Serve["tailscale serve"]
  Serve -->|HTTP + Tailscale-User-Login| Web["host server, 127.0.0.1:47472"]
  Web --> Hub
  Hub -->|local endpoint| This["this machine's sessions"]
  Hub -->|ssh / tailnet relay| Others["other machines' servers"]
```

- **What runs where.** On the host, while Phone access is on (off, it connects to nothing, so a server stopped on purpose stays stopped), `gentle-shell-server` keeps one connection to each machine of its list (`hub.rs`): its own sessions through its local endpoint, the others the way the app reaches them (`ssh://`, `tailscale://`), each tried again with a growing wait up to a minute; a paired machine is skipped. A machine out of reach keeps the sessions it last listed and when it was last seen, none of them shown as working. The host lists itself by its Tailscale machine name (the first label of `tailscale status`'s `Self.DNSName`), or, without Tailscale or MagicDNS, by `hostname` without its domain; read once, when the phone first asks. The phone's client lives in `crates/server/web/` (`index.html`, `app.js`, `app.css`, `manifest.webmanifest`, `sw.js`, `icon.svg`), embedded into the binary at build time and served with its API on `127.0.0.1` (and `::1`), port 47472 by default (`web.rs`). Viewing a session attaches to it as one more client, on a connection of its own; leaving detaches. It never starts a second agent.
- **Turning it on.** On the host, Configuration → Remote access → Tailnet → **Phone access**, or `gentle-shell-server run --web[=PORT]` (also `start` and `install`). The switch is kept in `<server state>/web.json`, so a restart keeps it; it serves only while the machine is the host. On another machine the page shows no switch but says why: only the host serves the phone, and a Windows machine can't be the host. Once it serves, the page shows `http://127.0.0.1:<port>/<prefix>/` (`/<prefix>` alone redirects there) and the command to run once on that machine, `tailscale serve --bg http://127.0.0.1:<port>/<prefix>`, with Copy command. That command maps the phone's `https://<machine>.<tailnet>.ts.net/` to the page under its secret path (see below); without it, the page isn't on the tailnet, and a request that doesn't carry the path gets 404. Then the phone opens `https://<machine>.<tailnet>.ts.net/`.
- **On a host without the app.** `gentle-shell-server phone-url` prints the same, or fails saying why (no server runs here, phone access is off, or phone access is not serving: the reason). It never starts a server.
  ```text
  Run this once on this machine:
    tailscale serve --bg http://127.0.0.1:<port>/<prefix>
  Then open https://<machine>.<tailnet>.ts.net/ on your phone, on the same tailnet, signed in to Tailscale as this machine's owner.
  ```
  `gentle-shell-server status` adds one line while phone access is on, `` phone access: serving; `gentle-shell-server phone-url` says how to reach it `` or `phone access: not serving (<reason>)`, and never prints the prefix, so its output can go in a bug report.
- **Not the tailnet address.** The server's tailnet listener (`tailscale://<machine>.<tailnet>.ts.net:47471`, the Tailnet card's address and QR) speaks the protocol Gentle Shell's own clients use, not HTTP: a phone's browser opening it gets nothing. The phone uses the `https://` address `tailscale serve` puts the page on.
- **Who can reach it.** Only connections from the host itself, naming it as `127.0.0.1`, `localhost`, `::1` or the host's own MagicDNS name (as `tailscale status` says it; another `*.ts.net` name gets 403). `tailscale serve` adds `Tailscale-User-Login`, which must be the host's owner in Tailscale (`tailscale status`, read again every 5 minutes); anyone else gets 403. A request without that header gets 403 too, unless the server runs with `--web-local`, for testing on the host itself. Any process on the host, another account's included, can connect to loopback and forge those headers, so everything is served only under a secret path prefix (32 random bytes in hex, owner-only in `<server state>/web-prefix`, made on first start) that only the owner and `tailscale serve` know; any other path gets 404. To rotate it, delete that file, switch Phone access off and on, and run the new command.
- **Pages of other sites.** Behind `tailscale serve` the prefix isn't in the phone's URL, and the browser on the owner's tailnet is the owner, so the server itself refuses what a page elsewhere could make that browser send: a `POST` must be `Content-Type: application/json` (415 otherwise; a form or a plain `fetch` from another site can't send that without CORS, and there are no CORS headers), and a request other than `GET` with `Sec-Fetch-Site: cross-site`, or with an `Origin` other than its own (`http://` or `https://` and the request's `Host`), gets 403 (a `GET` from a link elsewhere opens the app; another site can't read what it answers).
- **Limits.** Up to 64 connections at once, event streams included (one more is closed at once); a request's head and body must arrive within 10 seconds in all, however slowly they trickle (408 otherwise); the head is let in (prefix, `Host`, owner, origin) before its body is read; up to 64 headers (431 past them), a head up to 16 KiB and a body up to 1 MiB (a message to the agent, which may carry images, up to 24 MiB within 2 minutes, two such at once; a third gets 503), only with a `Content-Length` (`Transfer-Encoding` gets 411). A phone viewing a session that falls 256 records behind has its stream closed, and its page reconnects for a fresh snapshot.
- **What the phone shows.** A session reads as it does on the computer: markdown with tables, nested and task lists, quotes and code (a mermaid flowchart drawn as a diagram), and the agent's generative UI (`gentle_ui`): diagrams and state machines laid out in layers, sequence diagrams, data models, timelines, tables, charts, checklists, boards, forms, change reviews, and html pages in a sandboxed iframe with an opaque origin: it can't reach the host's API, and its CSP blocks fetching anything, though its scripts could still navigate the frame itself away. A checklist tick, a card move, a form submission or a set of review decisions goes back to the agent as a `/gentle-ui:event` message. To accept changes in a review, select the hunks and tap **Send decisions**. Sending does not apply the changes; the next review update shows which hunks the agent has applied. Above the composer, the agent's plan (its latest `todo`); under it, the model and effort (`get_state`, `set_model`, `set_thinking_level`), the context used (`get_session_stats`, with Compact), and what the session's Gentle Shell extension reports: profiles, subagents, background processes and uncommitted changes with their diffs. Images can be attached or pasted; the phone shrinks them to at most 1600 px a side before sending them with the message. The images of a message and of a tool's result (a screenshot the agent read, one attached on the computer) show as thumbnails under it, even while the tool call is folded; a tap opens one full size. Only PNG, JPEG, WebP and GIF are drawn. **Stats** shows each machine's subscription usage (`get_subscription_usage`, with Refresh) and the project's last 7 days (`get_usage_stats`).
- **Notifications.** On the phone, Settings → Notifications → **Notify this phone** subscribes it to Web Push with the host's own VAPID key (P-256, made on first use, owner-only in `<server state>/web-push-key.json`; subscriptions in `<server state>/web-push.json`, at most 16, one the push service says is gone dropped). While Phone access serves, the host watches its machines (`push.rs`) and, when a session starts waiting for you, stops with an error or finishes working, pushes each subscribed phone its title and state alone, `Needs you · mac`: nothing of the conversation goes through the push service (Google's for Chrome, Apple's for Safari), and each message is encrypted for its phone (RFC 8291, `aes128gcm`). A yes/no question comes with **Approve** and **Deny**, answered from the notification (`POST /api/approve`) without opening the app; tapping it opens the session. A phone already showing that session isn't notified. **Send a test** checks the whole way. The phone must be on the tailnet to approve or open, not to be notified.
- **More channels.** On the host, Configuration → Remote access → **Notifications** lists the phones Web Push reaches and sets up **ntfy**: a topic URL (`https://ntfy.sh/<topic>` or one on your own server) and an optional access token, switched on and off there, kept owner-only in `<server state>/notify.json` (`notify.rs`). The same events go to every channel switched on, with the same privacy: the session's title as the `Title`, `Needs you · mac` as the body, `Priority: high` when a session needs you, and a `Click` link opening the session on the phone only when the host has a `*.ts.net` name; nothing of the conversation. A channel that fails is logged and the others still go. **Send a test** on each says why one didn't go (ntfy's own answer when it isn't 2xx). The token is never shown again: the page only says one is saved. Like Web Push, they go out while Phone access is on.
- **Moshi isn't offered.** Its end-to-end encryption keeps the key in `moshi-hook` on the machine that sends and the phone fetches it over SSH, and its public webhook takes plaintext; so the host can't send an end-to-end encrypted Moshi notification through Moshi's documented API.
- **Desktop requests.** `POST /api/desktop` (`{machine, session, method, params}`) asks a session's extension one Desktop request (`hub.rs` sends it as the relay's `desktop` message and waits for the widget that answers it), only among those offered to the phone: the usage and subscription reads and refresh, `list_subagents`, `cancel_subagent`, `list_jobs`, `get_job_output`, `cancel_job`, `get_changes`, `get_change_diff`, `get_status`, `get_config` of the profiles alone, and `apply_profile` to the session only (`mode: "session"`). Anything else gets 403: settings, telemetry, sessions and credentials stay with the computer.
- **If it can't listen.** With its port taken, Phone access says why on the page and its hub stays off (no machine is connected); it tries again every 30 seconds while it is switched on and the machine is the host, and serves once the port is free.
- **Shared machines.** Use a host that only you log in to. The prefix also lives in `tailscale serve`'s configuration, and on Linux `tailscaled` lets every local account read its status and that configuration (`tailscale serve status --json`) unless it is set up to restrict them; another account on the host can then read the prefix and reach Phone access as `tailscale serve` does. The server can't prevent that.

## Sessions

A session is one agent: a `gentle-shell --mode rpc` the server started. A tab on this computer *follows* it: closing the tab ends its agent after a 5-minute undo window (⇧⌘T brings it back); **Leave running in background** only detaches. A paired machine's tab asks what to do the first time: **Leave it running** only detaches there, **End it** sends the same close (with `undo` when its pairing host answered `"closeUndo": true`, plain otherwise), and **Cancel** keeps the tab. Tick **Remember this answer for other machines** to skip the question next time; Configuration → Remote → **Closing a tab whose agent runs on another machine** puts it back to asking. A server whose `hello` does not offer `"closeUndo"` asks the same question, because its close can't be undone; a session this computer's server runs, or a server that offers the undo window, keeps its undoable close with no question. A machine's `hello` reports what its server does (`"closeUndo": true`, `"exec": true`, `"engram": true`, `"files": true`, `"login": true`…), as SSH and tailnet clients hear it.

```mermaid
sequenceDiagram
  participant Tab as Remote tab
  participant Host as Server
  participant Agent as gentle-shell --mode rpc
  Tab->>Host: {"type":"open","id":"o1","cwd":"~/code/app"}
  Host->>Agent: starts it in that folder
  Host-->>Tab: sessions (lists it), then {"type":"opened","id":"o1","session":"19a…-7"}
  Tab->>Host: {"type":"attach","session":"19a…-7"}
  Host->>Agent: get_messages, get_state
  Host-->>Tab: snapshot (conversation, state, open questions)
  loop while attached
    Agent-->>Host: events, UI requests
    Host-->>Tab: {"type":"event",…}
    Tab->>Host: {"type":"request","id":"d-3","command":{"type":"prompt",…}}
    Host->>Agent: the command, under the host's own id
    Agent-->>Host: response
    Host-->>Tab: {"type":"response","id":"d-3",…}
  end
  Tab->>Host: {"type":"close","session":"19a…-7","undo":300} (tab closed): hidden, the agent runs on for 5 min
  Tab->>Host: detach
  Tab->>Host: attach (⇧⌘T within the 5 min): the close is undone
  Tab->>Host: {"type":"close","session":"19a…-7"} (× of a detached row): the agent stops
```

- **Open.** The server starts an agent in the folder.
- **Close.** The server stops the agent; with `undo` (seconds, at most 600), it first keeps it running that long, listed `closed` (no client shows it) and no longer saved for a restart, and an `attach` meanwhile undoes the close. While another client is attached to it, a close with `undo` only detaches the closing client (answered `detached`): the agent runs on for the other.
- **Ids.** A session id is 64 random bits in hex and survives restarts. It is never reused, so a tab still following a session that is gone gets "there is no such session" and never picks up another session.
- **Restarts.** A server saves its sessions (folder, title, conversation file) and starts them again when it starts: same id, the conversation resumed, marked "restored" until the agent runs again. What was running at the restart, and its open questions, are lost; tabs following the session reattach to it.
- **Answers.** A question (confirm, select, input) goes to every client; the first fitting answer wins, from any client, and everyone sees it resolved.
- **Activity.** A server's list says what each agent does: `working`, `waiting` (a question is open), `idle`, or `error` (it exited failing; the session stays listed with why until it is closed), and since when. The sidebar shows a spinner, an amber dot or a red dot; while the machine is unreachable its sessions read "last seen <time>", never as still working.
- **Back-pressure.** A client more than 256 records behind is dropped; the others never wait for it.

### What a machine's connection goes through

```mermaid
stateDiagram-v2
  [*] --> Connecting
  Connecting --> Connected: hello answered
  Connecting --> Unreachable: name, route or TCP failed
  Connecting --> Refused: login, owner check or protocol refused
  Connected --> Connecting: connection dropped
  Unreachable --> Connecting: every 5 s
  Refused --> Connecting: every 5 s
```

While a machine reconnects, its tabs say "Reconnecting to <machine>…" and attach again with a fresh snapshot once it is back.

## Terminals on a relay

In the desktop **Machines** sidebar, click **+** on a connected machine:

- **Agent** opens the remote folder picker. Choose a folder to start a Gentle Shell agent there.
- **Terminal** opens a shell in the remote account's home directory, without a folder picker. It is there when the machine's server has terminals: a Linux or macOS server of this version, reached over SSH, the tailnet or paired. Windows servers and older ones don't; they still offer **Agent**.

From a tab of that machine (one following its session, or one of its terminals), a new terminal (**New Terminal Tab**, or a terminal split beside the focused pane) opens there too, never on this computer: in the session's folder, or the focused terminal's, as a terminal here opens in a tab's folder; in the home folder (`~`) when the machine lists none. In a tab that mixes panes of this computer and of other machines, the focused pane decides: a terminal or agent of this computer opens the new terminal here, one of another machine opens it there; any other focused pane leaves it to the tab's panes of another machine. The Git history's **Open terminal** on another machine's repository opens a terminal there too, in the repository's folder. When it can't, it says why in terms of terminals: that machine's server doesn't offer them, or the machine isn't connected.

A terminal request the machine doesn't answer within 10 seconds (open, attach, list, close) fails with a warning instead of waiting for good; closing a detached terminal's pane then closes it anyway. A shell the machine opens after its open failed that way is closed there as soon as it answers, so no shell is left running with no pane to show or end it. When the machine's terminals can't be listed, a line under it says why (its tooltip has the whole reason) until a listing works; it isn't asked again by itself, only when the machine reconnects, a terminal opens or ends, or a focused shell of it writes (below).

The machine lists each shell's folder as it is now, read from the shell's process (Linux and macOS servers), so after a `cd` there it lists the new one; a server that can't tell (an older one, the process unreadable, its folder deleted) lists the folder the shell opened in. While one of its shells is focused, the app asks the machine for that listing again once one of its shells wrote since the last listing (a `cd` prints the prompt again), at most once a second (an ask within the second waits for it, so the last `cd` isn't missed), never while a listing of it is still unanswered (a slow machine never piles them up), and never while they write nothing. A shell that keeps writing in the same folder (`tail -f`, a build) has the machine asked less and less often: each listing that gives the same folders doubles the wait, up to 30 seconds, and one that gives another folder, or focusing a shell of that machine, brings it back to a second. The docked Files, Git and Memory then follow the folder it lists for the focused shell. A shell of this computer is followed the same way without asking anyone: its folder is read from its process when it writes (at most once a second, the last write never missed) and when its pane gains focus, never on a redraw, and the docked Files, Git and Memory then look again (Linux and macOS; on Windows, and for a WSL or command backend's shell, they keep the folder it opened in).

Terminals are for whoever may run a program there (`exec`, below): this machine's programs and SSH, a paired device, the owner over the tailnet. Someone let in only by `--tailnet-allow-identified` is refused, and phone access has no way to them.

Live relay terminals appear automatically under their owning machine in the expanded **Machines** sidebar when Desktop connects or reconnects, even if the machine isn't selected. A standalone relay terminal tab doesn't also appear under local **Workspaces**. Click a row to show its attached pane or to attach to a listed shell that isn't connected to a pane. Reattaching to a disconnected pane reuses it and shows the relay's recent output; if the attach fails, its old scrollback remains available. Only one connection at a time can control a shell.

The row's **×**, closing the terminal's pane or an individual terminal tab, **End Terminal** in the terminal's context menu, and typing `exit` all end the remote shell, as closing a local terminal window or typing `exit` there would: closing hangs up what it started, background jobs included, and a job started with `nohup` keeps running; after `exit`, the jobs it left in the background keep running. There is no undo. Quitting Desktop or losing the connection only detaches: the shell keeps running on the relay. A pane that loses its connection keeps its scrollback. Shells aren't restored when the relay restarts, and remote terminal tabs aren't restored with the workspace.

Copy and paste still work when you initiate them. A remote shell can't read or replace your desktop clipboard through terminal escape sequences.

## The Gentle Desktop channel through the relay

Profiles, the permission mode, subagents and jobs, review mode and the rest of Configuration's live state come from Gentle Shell's Desktop channel: the app sends `/gentle:desktop <json>` prompts and Gentle Shell answers with a widget record carrying the same `requestId`. On a remote tab those must come from the remote machine, and the session may be followed by several clients at once (this computer, another computer, a paired device), each numbering its requests `desktop-1`, `desktop-2`…

So a remote tab never sends that prompt as a `request`. `RemoteSession` sends a `desktop` message instead, and the host tags the request with the attachment before it reaches Gentle Shell:

```mermaid
sequenceDiagram
  participant A as This computer (attachment 4)
  participant B as Another device (attachment 9)
  participant Host as Host
  participant GS as Gentle Shell
  A->>Host: {"type":"desktop","id":"d-5","payload":"{…\"requestId\":\"desktop-1\"…}"}
  Host->>GS: /gentle:desktop {…"requestId":"relay-4-desktop-1"…}
  GS-->>Host: setWidget gentle-desktop-rpc {…"requestId":"relay-4-desktop-1"…}
  Host-->>A: event with "requestId":"desktop-1"
  Note over Host,B: B gets nothing for it: not its tag
  GS-->>Host: setWidget {…"seq":12,"event":"config_changed"…}
  Host-->>A: event (events reach everyone)
  Host-->>B: event
```

- The device's payload must be a JSON object of at most 64 KiB with a `requestId` of 1 to 64 bytes; the tag goes before it.
- A `/gentle:desktop` prompt is refused inside `request`, in any spelling: Desktop requests go as `desktop`. A `/gentle-ui:event` prompt is tagged per attachment, so its outcome reaches only the client that sent it.
- A host from before `desktop` answers "unknown message type"; the tab then says that machine's `gentle-shell-server` needs updating, and Profiles stays unavailable there.

### Profiles on a remote tab

Profiles on a tab of another machine shows and changes that machine's profiles only, through its Gentle Shell over this channel (`get_config`/`set_config`, `apply_profile`, `list_agent_definitions`): the list, Save, Make default, Use in this session, Use in this repo and Publish all act there, and the model picker offers that agent's models (its `get_available_models`). It never reads or writes this computer's `profiles.json`, routing, Pi settings, agent folders or Claude accounts for it, and never sends this computer's model to that session.

When that machine's Gentle Shell can't serve its configuration (no Desktop extension, a gentle-pi without `get_config`, the channel failed, or the session's connection is down), the screen says so, naming the machine, and shows nothing else. An older Gentle Shell there without `apply_profile` can't Make default from here either: run `/gentle:profiles` in a terminal on that machine.

The phone does the same: its Profiles sheet asks the session's own machine (`POST /api/desktop` goes through `hub.rs` to that machine's server and agent), says whose profiles they are when that machine isn't the host, and names it when it can't show them.

### Past conversations (`/resume`) on a remote tab

`/resume` (and the sessions screen) on a tab of another machine lists that machine's saved conversations, through its Gentle Shell over this channel (`list_sessions`, paged): "This project" is the session's folder there, as that machine listed it (the header names the folder and the machine), and "All" every project there. Choosing one resumes it there, in the same tab (`switch_session` by id); the current one just closes the screen. It never reads this computer's session files for it, and never opens a tab here for one of them: a conversation of another folder there says it can't be resumed in this tab, naming the machine. Renaming and deleting a past conversation of that machine isn't offered from here (it says so); use `/resume` in a terminal there.

When that machine's Gentle Shell can't list or switch by id (no Desktop extension, a gentle-pi without `list_sessions`/`switch_session`, or it hasn't said yet), the session's connection is down, or a read fails, the screen says why, naming the machine, and lists nothing; Reload asks again. The phone is unchanged: its `POST /api/desktop` refuses `switch_session`.

## Running a program there (`exec`)

The base for git, Setup and Engram on another machine's sessions (#715): a client asks the server to run one program in a folder there and gets its exit code and output back. A remote tab's Git runs through it (Where to find it in the app, below); `pi_rpc::remote::Execs` is the client end.

```mermaid
sequenceDiagram
  participant App as App (the machine's owner)
  participant Server as gentle-shell-server
  participant Git as git (child of the server)
  App->>Server: {"type":"exec","id":"e1","cwd":"/home/me/app","argv":["git","status","--short"]}
  Server->>Git: started directly in /home/me/app, PATH = the login PATH
  App->>Server: {"type":"list"} (goes on meanwhile)
  Server-->>App: {"type":"sessions",…}
  Git-->>Server: exits 0, prints " M src/main.rs"
  Server-->>App: {"type":"exec_result","id":"e1","code":0,"stdout":" M src/main.rs\n","stderr":"","truncated":false}
```

- **Who may.** Only a client the server admits as the machine's owner: this machine's programs and SSH (both at its local endpoint), a paired device (the owner confirmed it), and the owner over the tailnet. Someone let in only by `--tailnet-allow-identified` gets `{"type":"exec_error","id":"e1","error":"only this machine's owner may run commands on it"}`. Phone access has no way to it. It is what the owner can already do through an agent's `bash`, without the agent.
- **How it runs.** `argv[0]` is found on the login PATH the server starts agents with and run directly, never through a shell (on Windows a `.cmd` or `.bat` runs through `cmd.exe`, as Rust starts batch files), with the rest as its arguments; `env` (optional) adds variables. Its stdin is empty. Several run at once, each on its own.
- **Limits.** `timeoutMs` 1 to 600000, 30000 when left out: past it, the program and what it started are stopped (on Unix asked first with SIGTERM, so a `git commit` can clean up, and killed 2 seconds later if still running) and the answer is `exec_error` "<program> took longer than <ms> ms and was stopped". They are stopped too when the client's connection closes (it left, or its device was revoked). Each of stdout and stderr is cut at 8 MiB as sent; `truncated: true` says the output isn't all the program printed: a stream was cut there, couldn't be read, or a process it left running still held it open 200 ms after it ended. Output that isn't UTF-8 has its invalid bytes replaced.
- **When it can't.** `exec_error` says why: the folder isn't there or isn't a folder, `program not found: <program>`, it couldn't start, it ran past its time, or the client isn't the owner. A malformed `exec` (a relative `cwd`, an empty `argv`…) gets `error` with its `id`, as any message does.
- **Older servers.** The server's `hello` says `"exec": true`; one that doesn't answers `exec` with `error` "unknown message type".

## Reading its memory (`engram`)

A remote tab's Memory (docked and the screen) shows that machine's Engram, read-only: the client asks the server for one of the five reads the app's Memory makes, and the server asks its own Engram and answers what it said.

```mermaid
sequenceDiagram
  participant App as App (the machine's owner)
  participant Server as gentle-shell-server
  participant Engram as Engram (that machine's)
  App->>Server: {"type":"engram","id":"m1","read":{"kind":"recent","project":"shop","limit":61}}
  Server->>Engram: GET /observations/recent?project=shop&limit=61
  Engram-->>Server: 200 [{"id":1,…}]
  Server-->>App: {"type":"engram_result","id":"m1","status":200,"body":[{"id":1,…}]}
```

- **Who may.** The same clients `exec` is for (the machine's owner: its programs and SSH, a paired device, the owner over the tailnet). Anyone else gets `{"type":"error","id":"m1","message":"only this machine's owner may read its memory"}`. Phone access has no way to it.
- **What it reads.** Only `project` (`cwd`: the project Engram assigns that folder), `recent` (`limit`, `project` or every project when left out), `search` (`q`, `limit`, `project`), `observation` (`id`) and `projects` (every project with its memory count, `GET /projects`, for Memory's project picker): each one `GET` on Engram's HTTP API. Nothing else, no writes, no other path; any other `read` gets `error`.
- **Where.** The server's own Engram, from the server's environment: `ENGRAM_URL` (trimmed), else `http://127.0.0.1:${ENGRAM_PORT:-7437}`, with `ENGRAM_HTTP_TOKEN` as a bearer token, straight there (`HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` are ignored, so the token goes nowhere else), the system's root certificates for `https`, 8 s, no redirects. `engram_result` carries Engram's status and JSON body (no `body` when it isn't JSON), up to 8 MiB (one exec stream's); a larger answer is `error` "Engram's answer is larger than 8 MiB". When Engram can't be asked, `error` says why: "Engram is not running on this machine" (nothing listens), "Engram didn't answer in 8 s", "ENGRAM_URL on this machine is not an address Engram can be reached at", "could not make a secure (TLS) connection to Engram on this machine", else "could not reach Engram on this machine"; the server's log keeps the cause (`engram read failed: …`).
- **Older servers.** The server's `hello` says `"engram": true`; with one that doesn't, the remote tab's docked Memory says that its server doesn't read that machine's Engram (or, without `exec` either, that Memory reads this computer) and the Memory screen is refused.
- **Choosing the machine.** The docked Memory follows the focus (an agent, a shell, a diff or file of a machine: that machine; anything here: this computer). Its header's machine picker (a monitor button with a caret, its tooltip naming the machine read) offers **This computer** and every machine in the list whose server says `"engram": true`, the one read marked, and shows only when there is at least one such machine. A machine chosen there is read instead of the focused one until another tab is shown (focusing another pane of the same tab keeps it; showing another tab lets it go and the focus decides again); it is read for the shown tab's session folder when the tab follows one of that machine's sessions, else for the first folder the machine listed (a session's, else a shell's), else, with no folder there, for every project (**All projects**, back to This project once Memory reads a folder again). A chosen machine removed from the list, or no longer reading its Engram, lets the choice go. The picker also shows while the panel says why it reads nothing, so another machine's memory can be read from there.

## Reading its files (`fs_list`, `fs_read`)

A remote tab's Files shows that machine's folder, and a file opened from it shows read-only: the client asks the server to list one folder level or read a file there, and nothing else.

```mermaid
sequenceDiagram
  participant App as App (a remote tab's Files)
  participant Server as gentle-shell-server (that machine)
  App->>Server: {"type":"fs_list","id":"fs-1","path":"/home/me/app","showIgnored":false}
  Server-->>App: {"type":"fs_list_result","id":"fs-1","entries":[{"name":"src","isDir":true,"hidden":false,"ignored":false},…],"truncated":false}
  App->>Server: {"type":"fs_read","id":"fs-2","path":"/home/me/app/README.md","limit":8388608}
  Server-->>App: {"type":"fs_read_result","id":"fs-2","len":1234,"modified":1765000000000,"data":"<base64>","truncated":false}
```

- **Who may.** The same clients `exec` is for. Anyone else gets `error` "only this machine's owner may read its files", and nothing is read. Phone access has no way to it.
- **What it lists.** One level of an absolute folder, as the app's own tree lists one here (`pi_rpc::remote::relay::listing`, shared by both): folders first, then files, by name; `.gitignore` (also a parent folder's, up to the repository's root as git reads them, so a nested repository isn't hidden by an enclosing one's `*`; outside any repository, before `git init`, too), `.git/info/exclude`, the global git excludes and `.ignore` honored, ignored entries listed marked only with `showIgnored`, `.git` never; symlinked folders count as folders. At most 5,000 entries; `truncated` says the folder has more (the tree then says it shows only the first ones). A folder that is there but can't be read (permission denied) gets `error` with the reason, never an empty listing.
- **What it reads.** Up to `limit` bytes (at most 8 MiB) of an absolute file, with its size and when it was last written (Unix ms); `truncated` when that isn't all of it (a file whose size the system reports as 0 but that has content, as `/proc` files do, says the size it read, and `truncated` when the limit cut it). `limit: 0` reads only the size and time: the open pane asks that to notice a write there, and reads the file again only when they changed (also when what it read then couldn't be shown: it waits for the next write). A folder, a missing file or a relative path gets `error` with the reason, and so does anything that isn't a regular file (a FIFO, a device, a socket), refused before it is opened so a read never waits on it.
- **Paths.** The app sends that machine's paths with `/` between names, whatever it runs on (`gentle_core::remote_path`): a folder or file inside the session's folder, and a new worktree's folder, are joined with `/`, never with `\` on Windows, and a `\` there is part of a name.
- **Read-only.** No message writes, creates, renames, moves, copies or deletes there; changing a file is the job of that tab's agent or a terminal there.
- **Older servers.** The server's `hello` says `"files": true`; with one that doesn't, the remote tab's Files keeps saying why it shows nothing.

## Signing in there (`login_open`, `login_input`, `login_close`)

A remote tab's Sign in (the Providers screen, and its `/login` and `/logout`) is about that machine's credentials: it lists that machine's providers, and every sign-in (a sign-in page, a device code, the prompts and their answers, an API key) and sign-out runs there and writes that machine's Gentle Shell `auth.json`, never this computer's. The server runs its own sign-in helper, the same `login-helper.mjs` the app runs here (`pi_rpc::LoginHelper`), and relays it over a connection the screen opens for itself, as a terminal does.

```mermaid
sequenceDiagram
  participant App as App (a remote tab's Sign in)
  participant Server as gentle-shell-server (that machine)
  participant Helper as login-helper.mjs (that machine's)
  App->>Server: {"type":"login_open","id":"login"}
  Server->>Helper: starts it (its gentle-shell, its homes)
  Server-->>App: {"type":"login_opened","id":"login"}
  App->>Server: {"type":"login_input","id":"login","request":{"type":"list"}}
  Helper-->>Server: {"type":"providers","providers":[…]}
  Server-->>App: {"type":"login_message","id":"login","message":{"type":"providers",…}}
  App->>Server: {"type":"login_close","id":"login"}
  Server-->>App: {"type":"login_closed","id":"login"}
```

- **Who may.** The same clients `exec` is for (`Via::runs_programs`). Anyone else gets `error` "only this machine's owner may sign in to its providers", and no helper starts. Phone access has no way to it.
- **What it relays.** `login_input`'s `request` is one of the helper's own requests, checked before it reaches the helper: `list`, `login` (`provider`, `authType` `oauth` or `api_key`), `logout` (`provider`), `response` (the prompt's `id` and `value`, at most 64 KiB), `cancel_prompt` (`id`), `cancel`; a provider id is 1 to 256 bytes without NUL. Anything else gets `error`, which never repeats what it carried. Each `login_message` is one line the helper wrote, as it wrote it, and only the messages it is known to write; a line longer than 1 MiB isn't relayed.
- **Bounds.** One helper per `id`, at most 2 open per client; one that hears nothing from its client for 30 minutes is stopped; `login_close`, the client's connection closing (it left, or its device was revoked) or the helper exiting ends it, followed by `login_closed`. The screen closes it when it goes.
- **Where.** The helper runs as the server's agents do: in the account's home, with the Gentle Shell and Node the server resolves (`resolve_backend`), under the homes it resolves (`resolve_homes`), so credentials land where that machine's agents read them. After a sign-in or sign-out there, the tabs following that machine's sessions ask their agent to reload its credentials (`reload_credentials`, through the relay's Desktop channel); this computer's tabs are left alone.
- **Never logged.** The server logs no request and nothing the helper writes (keys, codes, sign-in links); only that a helper stopped for being idle.
- **The sign-in page opens here.** A sign-in page or device code opens in this computer's browser; a provider whose sign-in returns to a local address on that machine can't reach it from here, so paste the code or the address the browser ended on into the screen, as the helper asks.
- **Older servers.** The server's `hello` says `"login": true`; with one that doesn't, or a machine that isn't connected, the screen says so by the machine's name and offers a terminal there, to run `gentle-shell` and then `/login`. It never shows this computer's providers for that tab.

## Where to find it in the app

| Place | What it shows |
| --- | --- |
| Sidebar → **Workspaces** | This machine's sessions: each open tab with its agent's state (a spinner while it works, an amber dot while it waits for you, a red one once it stopped failing), then the sessions left running in background with no tab, detached; **Other folders** holds the detached ones in no workspace's folder. A detached session opens as a tab attached to it; its **×** stops it. |
| Tab menu (right click) → **Leave running in background** | On a tab whose agent a server runs: closes the tab and leaves the agent running, detached. |
| Sidebar → **Machines** (under Workspaces, only with another machine) | Each other machine with its connection dot (green connected, amber unreachable, red refused, a spinner while connecting) and session count. A click selects the machine. In **+**, **Agent** opens the remote folder picker and **Terminal**, when available, opens the remote home directly. Each agent session opens or shows its tab, and its **×** ends it there. Live relay terminals also list under their owner without selecting it; each terminal's **×** ends that shell. |
| Palette (⌘K) → **Workspaces** | The same machines and sessions, and **New session on …**. In **All**, once something is typed. |
| Palette (⌘K) → **Tabs** | This machine's detached sessions too, after the tabs, marked detached: choosing one opens it. |
| Palette (⌘K) → **Add a machine** | Opens Configuration → Remote access, where machines are added. |
| Workspace menu (horizontal tabs) | The machines, their sessions and a new one. |
| ⌘O with a machine selected | Browses that machine's folders instead of this computer's. |
| ⌘O, or the Files header's folder name, with a pane of another machine focused (its agent, a shell there, a diff or file of it) | Browses that machine's folders, from the folder the tab's Files (else Git) show there. **Show in this tab** shows the folder browsed in that tab's Files (read-only) and Git (Changes, Branches, history) on that machine; **Open here** still starts a session there. A tab of this computer keeps this computer's picker. |
| Configuration → **Remote access** → Machines (first on the page) | The other machines, and This machine with how its own server stands (its sessions are under Workspaces); **Make host** on each that can be the host, a **Host** chip on the one that is. One **Add a machine** field takes a pairing link (`gentle-shell://pair…`), an SSH address (`ssh://user@host`, `user@host`) or a tailnet one (`tailscale://host`, `ts://host`), told apart by `gentle_core::remote_machines::NewMachine`; **This computer's name there** shows only while it holds a pairing link. **Add** (or Enter) adds it; rename, remove. While a pairing link is added, the code the other machine's owner confirms shows here. The last add's result shows under the field. |
| Configuration → **Remote access** → Share this machine (Host, Pair a device, Paired devices, Tailnet) | This machine's server as a pairing host: on/off, listen address and port, the address devices reach, a one-time code as QR and link, the device asking to pair with the code it shows and Confirm or Deny, paired devices with Revoke; **Reachable from the tailnet** on or off, and while it listens there, the tailnet address as a QR. The app sends the setting to its server and shows what the server answers; the server keeps listening after the app quits. A **Host** chip in the title bar while it listens. |

A remote tab shows its conversation, and its Git when that machine's server runs `exec` (its `hello` says `"exec": true`): the sidebar's Changes and Branches, the docked Git history and the tab's Git status read the session's folder on that machine, and their actions (stage, unstage, discard, commit, push, pull, fetch, switch, stash, branches, tags, worktrees…) run there, as the person's own, with the same `git` commands the app runs here (`git::Folder`, sent through `pi_rpc::remote::Execs`). A new terminal (tab or split) asked for that tab opens on that machine, in the session's folder (its home when none is listed), when its server has terminals (Terminals on a relay, above); otherwise it says that the server doesn't offer terminals or that the machine isn't connected. Its Memory, docked and the screen, reads that machine's Engram for the session's folder when its server says `"engram": true` (Reading its memory, above); what goes wrong there (Engram not running, the machine unreachable) shows in the panel naming the machine. Its Files, when its server says `"files": true` (Reading its files, above), lists the session's folder on that machine, polled there every 3 s while shown, one round of listings at a time (a slow machine never piles them up): open folders list there too, and Show Ignored Files works as here. A folder that can't be listed there says why: an open folder with a warning on its row (its tooltip has the reason), the root over the rows it showed before, or in their place when there were none; a folder of more than 5,000 entries says it shows only the first ones. The header's folder name (or ⌘O) opens that machine's folder explorer instead of this computer's picker, from the folder shown; **Show in this tab** there lists another of its folders in the tab's Files and points its Changes, Branches and docked history at it, on that machine, while the tab's focus is on that machine, until the tab closes or another folder is picked (it isn't kept when the app starts again); the tab's agent stays in its own folder. A server that offers `files` but not `exec` lists Files there and its Changes and Branches say why Git isn't available for the tab. Clicking a file (or Enter, Open to side, Open in new tab) opens it in the preview pane, read on that machine and read-only, marked **Read-only** with why: text with syntax colors, Markdown rendered, a binary or too-large file saying so as here (past 8 MiB it doesn't load), and a write there followed. Its images saved on that machine, and its links to files there, don't open here (the preview says so for images; images from the web and embedded ones show). The pane is that machine's: no Save, no Open with the default app, not kept to reopen when the app starts again, not split into a file here; while it is focused, Files, Git and Memory (docked and the screen) stay on that machine, until the machine is removed (Files and Memory on the tab's session folder, also for a diff of the repository above it, so the open folders stay as they were; the pane's own folder when the tab follows no session of that machine; with a server that doesn't read its Engram, Memory says why, docked, and the screen is refused). The tree's context menu keeps Open and the paths (insert, copy, copy relative), and says the files are read-only there; New file, New folder, Rename, Duplicate, Cut, Copy, Paste, Move to Trash, Reveal and Open with the default app aren't offered, and their shortcuts say why instead; a row can't be dragged onto a tab. The file finder searches this computer, so it isn't shown. Browser reads this computer, and so does Files with a server from before `files`: they say so instead of showing the wrong machine: the sidebar's Files tab says that machine's server doesn't read its files (naming Memory too when it doesn't read its Engram, and Browser, which shows this computer), and the Changes review and Tower, asked for that tab, are refused with a notification that says this reads this computer and that its conversation and Git (in the sidebar) are what it has. With a server from before `engram`, Memory does the same: docked it says why, and the screen is refused. With a server from before `exec`, Git says so too, as before. Paths git prints there stay that machine's: nothing opens them on this computer. Open terminal opens a terminal on that machine in the repository's folder (or says why it can't, as a new terminal does). Clicking a change (or Enter), staged, unstaged or untracked, and a commit's file in the history open its diff, read-only, as git prints it on that machine (an untracked file's content too, through `git diff --no-index`; a binary one shows as a binary change): the pane is that machine's, so it has no Open with the default app, isn't kept to reopen when the app starts again and isn't split into a file here; a diff the machine sends only part of, or can't send, says so. Clicking the change again reads it again. Changes' Open file opens the file in the preview pane read on that machine, read-only, as Files opens one, when its server says `"files": true`; with a server from before `files`, and always for Open in an editor and Explain, they stay in their place and, when used, say in a notification that this opens on this computer, where that machine's files aren't, and to use the tab's agent or a terminal there; the docked Git history has no button to the full Git pane. A worktree's agent starts as a session there. An action whose answer doesn't come (the connection dropped, or the machine didn't answer in time) says why and is never sent again by itself: it may have run there. Open a shell on a capable relay from its machine's **+ → Terminal**. Its Sign in (Providers, `/login`, `/logout`) signs in on that machine when its server says `"login": true` (Signing in there, above), its header naming whose credentials they are; otherwise it says why and offers a terminal there. The models the picker lists are the remote agent's.

## Setting up a server

On the machine, as the account the agents should run as:

```sh
curl -fsSL https://raw.githubusercontent.com/Gentleman-Programming/gentle-shell-gpui/main/packaging/server/install.sh | sh
gentle-shell-server install                 # starts with the machine (systemd user unit, launchd agent or Run key)
gentle-shell-server install --tailnet       # same, also listening on Tailscale
gentle-shell-server status                  # lists its sessions, and whether it serves the phone
```

Windows: `irm https://raw.githubusercontent.com/Gentleman-Programming/gentle-shell-gpui/main/packaging/server/install.ps1 | iex`. Gentle Shell and its sign-ins must be set up on that machine: the server starts agents the way the app does (`$GENTLE_SHELL_BIN`, the self-contained install, else `gentle-shell` on the login PATH).

Then in the app: Configuration → Remote access → Machines → **Add a machine** → `ssh://user@host` or `tailscale://host` → **Add**.

### Terminals on the server

A server on Linux or macOS opens interactive shells for whoever may run a program on it (`exec`): this machine's programs and SSH as that account, a paired device, the owner over the tailnet. There is no option to switch them on or off. Allowing other identified tailnet users to connect does not give them terminals, and phone access can't reach them. A server on Windows has none.

Disconnecting leaves the shell running on the relay, so a client can reattach and see recent output. Explicitly closing the terminal ends its shell as closing a local terminal window does: the server hangs up the shell's session (SIGHUP to every process group in it) and a second later kills (SIGKILL) the shell and its foreground job if they are still there; a background job that ignores the hangup (`nohup`) keeps running. A shell that exits by itself leaves its background jobs running, as a local one does. Listing the terminals gives the folder each shell works in now (after a `cd`), else the one it opened in. Stopping or restarting the server also ends its shells that way; unlike agent conversations, terminals are not restored. A server whose terminals can't start serves without them and doesn't offer them. See [the relay wire contract](integrations.md#headless-server-cratesserver-pi_rpcremotessh-pi_rpcremotetailnet).

### Windows: a machine to reach, not one to rely on while you're away

A Windows machine works as one more machine: the app, a phone or another server reach it and drive its sessions. Keep it to that role for now, because:

- **Its server runs only while you're signed in to Windows.** `install` registers it under the account's Run key (no admin), so it starts at sign-in and stops at sign-out; its sessions come back restored at the next sign-in, but nothing reaches them in between. A Mac (launchd) or Linux (systemd user unit with linger) keeps running without anyone signed in. Running as a Windows service would need admin and isn't built.
- **Reaching it over SSH needs setup there.** Windows' OpenSSH Server is installed with admin, and its default shell should be PowerShell: with `cmd.exe`, remote commands fail. Over Tailscale (`install --tailnet`) it needs nothing more.
- **`rpc` stops without a clean detach.** Ctrl+C ends the process at once; the server lets go of the session when the connection drops and the agent runs on, but the exit code isn't 0.
- **Not tried on a real Windows machine yet:** only CI builds and tests it there.

For a machine that has to be there while you're out (a host the phone reaches, for example), use a Mac that doesn't sleep or a Linux box or VPS. That is why a Windows machine doesn't offer **Make host**.

After updating the server to a version with new messages, restart it there: `gentle-shell-server install` restarts the service. It brings its sessions back with their conversations; what was running in them at that moment is interrupted.

## From a terminal

The server's sessions without the app, on the machine itself or over SSH:

```sh
gentle-shell-server list                    # ID, STATE, TITLE, CWD of this machine's sessions
gentle-shell-server list --json             # [{"id":"…","state":"idle","title":"…","cwd":"…"}]
gentle-shell-server rpc <id>                # one session in Pi's RPC protocol, on stdin and stdout
ssh host gentle-shell-server rpc <id>       # the same from another machine
```

`list` fails when no server runs (it never starts one); with none it prints `no sessions`, or `[]` with `--json`. `rpc` starts the server if needed and attaches to the session as one more client, beside any tab following it. It speaks Pi's RPC protocol (the JSONL of `gentle-shell --mode rpc`): each stdin line is a command and its `response` comes back with the command's own `id`; the agent's events go out as it writes them; the questions open when it attaches come first, as `extension_ui_request`, and an `extension_ui_response` answers one (the first answer from any client wins). It doesn't print the conversation: ask with `get_messages` or `get_state`. A line that isn't JSON gets Pi's parse error and the bridge goes on.

```text
> {"id":"a","type":"get_state"}
< {"id":"a","type":"response","command":"get_state","success":true,"data":{…}}
> {"type":"extension_ui_response","id":"q1","confirmed":true}
```

End of input (once the commands sent have their responses), and on Unix Ctrl+C or SIGTERM, detach and exit with 0: the agent runs on (on Windows Ctrl+C ends it at once, see the Windows notes above). If the session ends (closed, its agent stopped, the server stopped), `rpc` says so on stderr and exits with 1. It never starts an agent of its own and never opens the session's file. Not done: Gentle Shell using the server by itself, or the server opening terminal panes (tmux, herdr).

## Security in one table

| Question | Answer |
| --- | --- |
| What listens on the network? | Over SSH, only sshd. With `--tailnet`, the server on its Tailscale addresses only. Phone access listens on loopback only; `tailscale serve` puts it on the tailnet. With Remote access on, the server's pairing host, on the address and port set in that machine's app (it keeps listening after the app quits). |
| Who can connect? | Phone access: the host's owner in Tailscale, through `tailscale serve` (its `Tailscale-User-Login`). SSH: whoever sshd admits. Tailscale: the machine's owner (by `tailscale whois`); with `--tailnet-allow-identified` anyone Tailscale identifies, who can read the machine list but not change it or the host. Pairing host: devices that paired with a one-time code, confirmed by the owner on that machine, and whose key it still lists; they can't change pairing, choose how an agent starts, or stop the server. |
| Locally, on the server's machine? | Unix: a socket in a 0700 folder. Windows: `127.0.0.1` plus a 256-bit token in the account's `%LOCALAPPDATA%`, compared in constant time. |
| What can a client do? | What the person could do at that machine's own app: run prompts, answer questions, open and close sessions, list folders. The machine's owner (local, SSH, a paired device, the owner over the tailnet) may also run a program there directly (`exec`), read its Engram (`engram`, read-only), list and read its files (`fs_list`, `fs_read`, read-only), sign in to model providers there with its own helper (`login_open`, `login_input`, `login_close`) and, on Linux and macOS, open a terminal there. Nothing an account there couldn't. |
| Encryption | SSH, WireGuard (Tailscale), or TLS with a pinned key (pairing host). |

More in [`security.md`](security.md).
