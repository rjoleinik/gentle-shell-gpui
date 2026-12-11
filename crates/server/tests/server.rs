//! The server end to end, as Gentle Shell Desktop reaches it over SSH: a
//! client runs `gentle-shell-server stdio` (here directly, as ssh would on
//! the other machine), which starts the server, and drives an agent through
//! it. The agent is a stand-in script named by `GENTLE_SHELL_BIN`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use pi_rpc::remote::relay;
use pi_rpc::remote::{Connection, Stream, plain};
use serde_json::{Value, json};

const SERVER: &str = env!("CARGO_BIN_EXE_gentle-shell-server");

/// A stand-in for `gentle-shell --mode rpc`: it answers every command with
/// success, `get_messages` with one message ("hello", or `$GENTLE_UI_MODE`
/// when set, with ` prompt=<file>` when started with
/// `--append-system-prompt <file>`, or "resumed <file>" when started with
/// `--session <file>`), `get_state` naming its conversation file
/// `conversation.jsonl` in its folder, `ask` with a confirm dialog whose id
/// is the command's `tag`, `run` and `settle` with a run's start and end,
/// `say` with the user's prompt "Fix the titles", `name` with the session
/// named "Auth fixes", `crash` by exiting with 3, `job` with a background job
/// that runs and `jobend` with that job done, `latestart` with an
/// `agent_start` a second after it was written, `held-turn` answering at
/// once and starting only when told, `slow-turn` answering after three
/// seconds then starting one second after its answer, `fails` with a failed
/// response, a `prompt` or `steer` whose message says `reject` with a failed
/// response and nothing else, `slow` with its answer a second later, from a
/// subshell so the stand-in reads commands meanwhile, and an Agent UI event
/// with the outcome widget, its `reply` back. `no-state` makes every
/// `get_state` after it fail, and `slow-state` makes it answer two seconds
/// later from a subshell (so the stand-in reads commands meanwhile), noting
/// that read in `slow-state-read`, both to test a conversation file that
/// can't be read in time. Each start appends
/// its pid and its arguments to `agents.pids` and `agents.args` in the
/// server's state folder.
const STAND_IN: &str = r#"#!/bin/sh
message=${GENTLE_UI_MODE:-hello}
prev=
for arg; do
  [ "$prev" = --append-system-prompt ] && message="$message prompt=$arg"
  [ "$prev" = --session ] && message="resumed $arg"
  prev=$arg
done
# How the server started it, and its pid: what the tests watch its
# process tree by.
if [ -d "$GENTLE_SHELL_SERVER_DIR" ]; then
  printf '%s\n' "$$" >> "$GENTLE_SHELL_SERVER_DIR/agents.pids"
  printf '%s\n' "$*" >> "$GENTLE_SHELL_SERVER_DIR/agents.args"
fi
[ -f no-file ] || touch conversation.jsonl
if [ -f log-sleep ]; then
  trap 'printf "healthy\n" >> ../project/state-probes; exit 0' TERM
fi
while IFS= read -r line; do
  case "$line" in *extension_ui_response*) continue ;; esac
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  tag=$(printf '%s' "$line" | sed -n 's/.*"tag":"\([^"]*\)".*/\1/p')
  data='{}'
  case "$line" in
    *'"type":"get_messages"'*) data="{\"messages\":[{\"role\":\"user\",\"content\":\"$message\"}]}" ;;
    *'"type":"no-state"'*) [ -d "$GENTLE_SHELL_SERVER_DIR" ] && : > "$GENTLE_SHELL_SERVER_DIR/no-state" ;;
    *'"type":"slow-state"'*) [ -d "$GENTLE_SHELL_SERVER_DIR" ] && : > "$GENTLE_SHELL_SERVER_DIR/slow-state" ;;
    *'"type":"get_state"'*)
      if [ -f stall-state ]; then
        printf 'probe\n' >> state-probes
        continue
      fi
      if [ -f "$GENTLE_SHELL_SERVER_DIR/no-state" ]; then
        printf '{"type":"response","id":"%s","command":"x","success":false,"error":"no"}\n' "$id"
        continue
      fi
      if [ -f "$GENTLE_SHELL_SERVER_DIR/slow-state" ]; then
        [ -d "$GENTLE_SHELL_SERVER_DIR" ] && : > "$GENTLE_SHELL_SERVER_DIR/slow-state-read"
        ( sleep 2; printf '{"type":"response","id":"%s","command":"x","success":true,"data":{"isStreaming":false,"sessionFile":"%s/conversation.jsonl"}}\n' "$id" "$PWD" ) &
        continue
      fi
      if [ -f emit-activity ]; then
        printf '%s\n' '{"type":"message_update","message":{"role":"assistant","content":[]}}'
      fi
      if [ -f no-file ]; then
        data='{"isStreaming":false}'
      elif [ -f agent-busy ] && IFS= read -r flag < agent-busy && [ -n "$flag" ]; then
        data="{\"$flag\":true,\"sessionFile\":\"$PWD/conversation.jsonl\"}"
      else
        data="{\"isStreaming\":false,\"sessionFile\":\"$PWD/conversation.jsonl\"}"
      fi ;;
    *'"type":"ask"'*) printf '{"type":"extension_ui_request","id":"%s","method":"confirm","title":"Go?","message":"Sure?"}\n' "$tag" ;;
    *'"type":"run"'*) printf '{"type":"agent_start"}\n' ;;
    *'"type":"settle"'*) printf '{"type":"agent_settled","aborted":false}\n' ;;
    *'"type":"latestart"'*) sleep 1; printf '{"type":"agent_start"}\n' ;;
    *'"type":"prompt"'*park-older*) older="$id"; continue ;;
    *'"type":"prompt"'*fast-newer*)
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{"disposition":"started"}}\n' "$id"
      printf '%s\n' '{"type":"agent_start"}' '{"type":"agent_end"}' '{"type":"agent_settled"}'
      continue ;;
    *'"type":"fail-older"'*)
      printf '{"type":"response","id":"%s","command":"prompt","success":false,"error":"preflight failed"}\n' "$older" ;;
    *'"type":"prompt"'*late-continuation*)
      ( while [ ! -f release-ack ]; do sleep .05; done
        printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{"disposition":"started"}}\n' "$id"
        while [ ! -f release-start ]; do sleep .05; done
        printf '%s\n' '{"type":"agent_start"}'
      ) &
      continue ;;
    *gentle:desktop*get_update_status*refresh*true*)
      ( while [ ! -f release-refresh ]; do sleep .05; done
        printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{"disposition":"handled"}}\n' "$id"
      ) &
      continue ;;
    *'"type":"prompt"'*held-turn*)
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{}}\n' "$id"
      continue ;;
    *'"type":"prompt"'*slow-turn*)
      ( sleep 3
        printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{}}\n' "$id"
        sleep 1
        printf '{"type":"agent_start"}\n'
      ) &
      continue ;;
    *'"type":"fails"'*) printf '{"type":"response","id":"%s","command":"x","success":false,"error":"no"}\n' "$id"; continue ;;
    *'"type":"slow"'*)
      ( sleep 1; printf '{"type":"response","id":"%s","command":"x","success":true,"data":{}}\n' "$id" ) &
      continue ;;
    *'"type":"prompt"'*reject*|*'"type":"steer"'*reject*)
      printf '{"type":"response","id":"%s","command":"x","success":false,"error":"no"}\n' "$id"; continue ;;
    *'"type":"job"'*) printf '{"type":"tool_execution_end","result":{"details":{"gentleJobs":{"jobId":"j1","status":"running"}}}}\n' ;;
    *'"type":"subagent"'*) printf '{"type":"tool_execution_end","result":{"details":{"gentleAgents":{"taskId":"a1","status":"running"}}}}\n' ;;
    *'"type":"jobend"'*) printf '{"type":"tool_execution_end","result":{"details":{"gentleJobs":{"jobId":"j1","status":"completed"}}}}\n' ;;
    *gentle:desktop*)
      request=$(printf '%s' "$line" | sed -n 's/.*\\"requestId\\":\\"\([^\\]*\)\\".*/\1/p')
      printf '{"type":"extension_ui_request","id":"d","method":"setWidget","widgetKey":"gentle-desktop-rpc","widgetLines":["{\\"requestId\\":\\"%s\\",\\"ok\\":true,\\"data\\":{\\"jobs\\":[]}}"]}\n' "$request" ;;
    *gentle-ui:event*)
      data='{"disposition":"handled"}'
      reply=$(printf '%s' "$line" | sed -n 's/.*\\"reply\\":\\"\(relay-[0-9]*-\)\\".*/\1/p')
      printf '{"type":"extension_ui_request","id":"w","method":"setWidget","widgetKey":"gentle-ui.outcome","widgetLines":["{\\"id\\":\\"s\\",\\"ok\\":true,\\"reply\\":\\"%s\\"}"]}\n' "$reply" ;;
    *'"type":"say"'*) printf '{"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"Fix the titles\\nmore"}]}}\n' ;;
    *'"type":"name"'*) printf '{"type":"session_info_changed","name":"Auth fixes"}\n' ;;
    *'"type":"crash"'*) exit 3 ;;
    *'"type":"prompt"'*) data='{"disposition":"handled"}' ;;
  esac
  printf '{"type":"response","id":"%s","command":"x","success":true,"data":%s}\n' "$id" "$data"
done
"#;

/// The account's ordinary `gentle-shell` as a bot fixture: started the way
/// `open` starts any session (`--mode rpc`, the server's own environment),
/// it keeps its conversation in the account's sessions folder, and appends
/// its pid to `bot-pids` and how it started to `bot-launches`. No real
/// launcher, provider, or account.
const BOT_STAND_IN: &str = r#"#!/bin/sh
set -eu
[ "$1" = --mode ] && [ "$2" = rpc ]
[ "$GENTLE_SHELL_INTERACTIVE_HOST" = 1 ] && [ "$GS_BOT_FIXTURE_AMBIENT" = inherited ]
printf 'launch\n' >> bot-launches
printf '%s\n' "$$" >> bot-pids
file="$GENTLE_SHELL_HOME/sessions/--project--/test.jsonl"
if [ "$#" -gt 2 ]; then
  [ "$3" = --session ] && [ -f "$4" ]
  file=$4
  printf 'resume\n' >> bot-launches
fi
[ ! -f wrong-home ] || file="$PWD/outside.jsonl"
while IFS= read -r line; do
  case "$line" in
    *'"type":"extension_ui_response"'*) printf '%s\n' "$line" >> bot-answers; continue ;;
  esac
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  data='{}'
  case "$line" in
    *'"type":"get_commands"'*|*gentle:desktop*) printf '%s\n' "$line" >> bot-handshakes ;;
    *'"type":"get_state"'*) data="{\"isStreaming\":false,\"sessionFile\":\"$file\"}" ;;
    *'"type":"get_messages"'*) data='{"messages":[{"role":"user","content":"normal snapshot"}]}' ;;
    *'"type":"prompt"'*)
      printf '%s\n' "$line" >> bot-prompts
      mkdir -p "${file%/*}"
      touch "$file"
      [ ! -f lost-ack ] || exit 3
      if [ -f slow-assignment ]; then
        ( sleep 8
          printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{"disposition":"started"}}\n' "$id"
          printf '{"type":"agent_start"}\n'
        ) &
        continue
      fi
      if [ -f assignment-turn ]; then
        data='{"disposition":"started"}'
        printf '{"type":"agent_start"}\n'
      else
        data='{"disposition":"handled"}'
        printf '{"type":"extension_ui_request","id":"consent","method":"confirm","title":"Approve?","message":"Continue?"}\n'
      fi ;;
  esac
  printf '{"type":"response","id":"%s","command":"x","success":true,"data":%s}\n' "$id" "$data"
done
"#;

/// A temporary home for the server's state, the stand-in and a project;
/// the server is stopped and the folder removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        // Short: the socket path must fit in sun_path.
        let dir = std::env::temp_dir().join(format!("gss-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let agent = dir.join("gentle-shell");
        std::fs::write(&agent, STAND_IN).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self(dir)
    }

    fn command(&self, arg: &str) -> Command {
        let mut command = Command::new(SERVER);
        command
            .arg(arg)
            .env("GENTLE_SHELL_SERVER_DIR", self.0.join("state"))
            .env("GENTLE_SHELL_BIN", self.0.join("gentle-shell"))
            .env("GENTLE_SHELL_SERVER_TEST_IDLE_FLOOR_SECS", "1");
        let bot_launcher = self.0.join("bot-launcher");
        if bot_launcher.is_file() {
            // The account's own `gentle-shell` and Gentle Shell home, here
            // synthetic: nothing is provisioned for the bot.
            command
                .env("GENTLE_SHELL_BIN", bot_launcher)
                .env("GENTLE_SHELL_HOME", self.0.join("account/agent"))
                .env("GENTLE_SHELL_CONFIG", self.0.join("account/config.json"))
                .env_remove("GENTLE_SHELL_ARGS")
                .env("GS_BOT_FIXTURE_AMBIENT", "inherited");
        }
        // A run from inside an agent tab inherits the tab's launch variables
        // (`GENTLE_UI_MODE`…), which the stand-in would answer with.
        for key in relay::LAUNCH_ENV {
            command.env_remove(key);
        }
        command
    }

    /// A client through `stdio`, past `hello`.
    fn client(&self) -> Connection {
        self.client_greeted().0
    }

    /// [`Self::client`], with the server's `hello`.
    fn client_greeted(&self) -> (Connection, Value) {
        Self::greet(self.command("stdio"))
    }

    fn greet(mut command: Command) -> (Connection, Value) {
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let connection = Connection::plain(Stream::Child(child), "test".into()).unwrap();
        connection.send(&plain::hello()).unwrap();
        let hello = plain::first_message(&connection, Duration::from_secs(20)).expect("hello");
        plain::check_hello(&hello).unwrap();
        assert_eq!(hello["server"], env!("CARGO_PKG_VERSION"));
        assert!(plain::closes_with_undo(&hello), "{hello}");
        (connection, hello)
    }

    fn project(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.command("stop").output();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The next message of `kind` (others skipped), within ten seconds.
fn next(connection: &Connection, kind: &str) -> Value {
    loop {
        let message = plain::first_message(connection, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("no {kind} came"));
        if message["type"] == kind {
            return message;
        }
    }
}

fn bot_request(connection: &Connection, message: &Value) -> Value {
    connection.send(message).unwrap();
    plain::first_message(connection, Duration::from_secs(10)).unwrap()
}

fn bot_create(scratch: &Scratch, id: &str) -> Value {
    relay::bot_create(
        id,
        &relay::BotSpec {
            name: "Notes".into(),
            instructions: " Summarize notes.\nKeep the links. ".into(),
            cwd: scratch.project().join("project").to_str().unwrap().into(),
        },
    )
}

fn bot_list(connection: &Connection) -> Value {
    let reply = bot_request(connection, &relay::bot_list("list"));
    assert!(
        matches!(
            relay::parse_bot_reply(&reply, "list"),
            Some(Ok(relay::BotReply::List(_)))
        ),
        "{reply}"
    );
    reply
}

fn created_bot(reply: &Value, request: &Value) -> Value {
    let Some(Ok(relay::BotReply::Created(bot))) =
        relay::parse_bot_reply(reply, request["id"].as_str().unwrap())
    else {
        panic!("{reply}");
    };
    let id = bot.id;
    assert_eq!(id.len(), 16);
    assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let mut definition = request["bot"].clone();
    definition["id"] = json!(id);
    definition["cwd"] = json!(dunce::canonicalize(definition["cwd"].as_str().unwrap()).unwrap());
    assert_eq!(
        *reply,
        json!({"type": "bot_created", "id": request["id"], "bot": definition})
    );
    definition
}

#[test]
fn private_bots_keep_concurrent_creates_on_their_machine_across_restart() {
    let scratch = Scratch::new("bots-restart");
    let (first, hello) = scratch.client_greeted();
    assert_eq!(
        bot_list(&first),
        json!({"type": "bots", "id": "list", "bots": []})
    );
    assert!(relay::supports_bot_definitions(&hello));
    let clients: Vec<_> = (0..8).map(|_| scratch.client()).collect();
    let ready = std::sync::Barrier::new(clients.len());
    let mut created = std::thread::scope(|scope| {
        let replies: Vec<_> = clients
            .iter()
            .enumerate()
            .map(|(i, client)| {
                let request = bot_create(&scratch, &format!("create-{i}"));
                let ready = &ready;
                scope.spawn(move || {
                    ready.wait();
                    created_bot(&bot_request(client, &request), &request)
                })
            })
            .collect();
        replies
            .into_iter()
            .map(|reply| reply.join().unwrap())
            .collect::<Vec<_>>()
    });
    let before = bot_list(&first);
    let mut listed = before["bots"].as_array().unwrap().clone();
    created.sort_by_key(|bot| bot["id"].as_str().unwrap().to_string());
    listed.sort_by_key(|bot| bot["id"].as_str().unwrap().to_string());
    assert_eq!(listed, created);
    assert!(listed.windows(2).all(|pair| pair[0]["id"] != pair[1]["id"]));

    let stopped = scratch.command("stop").output().unwrap();
    assert_eq!(stopped.status.code(), Some(0));
    assert_eq!(stopped.stdout, b"stopped\n");
    assert!(stopped.stderr.is_empty(), "{:?}", stopped.stderr);
    drop((clients, first));

    let (restarted, hello_again) = scratch.client_greeted();
    assert_ne!(hello_again["instance"], hello["instance"]);
    assert_eq!(bot_list(&restarted), before);
    assert_eq!(
        bot_request(&restarted, &json!({"type": "list"})),
        json!({"type": "sessions", "sessions": []})
    );
    assert!(
        !scratch
            .project()
            .join("project/conversation.jsonl")
            .exists()
    );
}

#[test]
fn private_bots_reject_invalid_requests_without_changing_the_list() {
    let scratch = Scratch::new("bots-invalid");
    let connection = scratch.client();
    let valid = bot_create(&scratch, "valid");
    let definition = created_bot(&bot_request(&connection, &valid), &valid);
    let before = json!({"type": "bots", "id": "list", "bots": [definition]});
    let name_error = "name must be nonblank text of up to 128 bytes without control characters";
    let instructions_error = "instructions must be nonblank text of up to 8192 bytes without NUL";
    let cwd_error = "cwd must be text of 1 to 4096 bytes without NUL";
    let folder_error = "cwd must name an existing folder on this machine";
    let shape_error = "bot must contain only name, instructions and cwd";
    for (field, value, reason) in [
        ("name", json!(5), name_error),
        ("name", json!("  "), name_error),
        ("name", json!("Notes\n"), name_error),
        ("name", json!("é".repeat(65)), name_error),
        ("instructions", json!(null), instructions_error),
        ("instructions", json!("\n"), instructions_error),
        ("instructions", json!("x".repeat(8193)), instructions_error),
        ("instructions", json!("x\0y"), instructions_error),
        ("cwd", json!(false), cwd_error),
        ("cwd", json!("x".repeat(4097)), cwd_error),
        ("cwd", json!("x\0y"), cwd_error),
        ("cwd", json!("project"), folder_error),
        (
            "cwd",
            json!(scratch.project().join("missing")),
            folder_error,
        ),
        (
            "cwd",
            json!(scratch.project().join("gentle-shell")),
            folder_error,
        ),
        ("id", json!("provided"), shape_error),
        ("launch", json!({}), shape_error),
        ("skills", json!([]), shape_error),
    ] {
        let mut invalid = bot_create(&scratch, "invalid");
        invalid["bot"][field] = value;
        assert_eq!(
            bot_request(&connection, &invalid),
            json!({"type": "error", "id": "invalid", "message": reason})
        );
        assert_eq!(bot_list(&connection), before);
    }
    for id in [Value::Null, json!(""), json!("x".repeat(257))] {
        assert_eq!(
            bot_request(&connection, &json!({"type": "bot_list", "id": id})),
            json!({"type": "error", "message": "id must be text of 1 to 256 bytes"})
        );
    }
    assert_eq!(bot_list(&connection), before);
}

#[test]
fn private_bots_bound_the_catalog_without_dropping_definitions() {
    let scratch = Scratch::new("bots-limit");
    let connection = scratch.client();
    let mut create = bot_create(&scratch, &"x".repeat(256));
    create["bot"]["name"] = json!("é".repeat(64));
    create["bot"]["instructions"] = json!("x".repeat(8192));
    let definitions: Vec<_> = (0..128)
        .map(|_| created_bot(&bot_request(&connection, &create), &create))
        .collect();
    assert_eq!(
        bot_request(&connection, &create),
        json!({"type": "error", "id": create["id"], "message": "at most 128 private bots can be stored"})
    );
    assert_eq!(
        bot_list(&connection),
        json!({"type": "bots", "id": "list", "bots": definitions})
    );
}

#[test]
fn private_bots_refuse_corrupt_state_and_do_not_acknowledge_failed_saves() {
    let scratch = Scratch::new("bots-storage");
    let connection = scratch.client();
    let path = scratch.project().join("state/bots.json");
    let create = bot_create(&scratch, "create");
    let refused = |request: &Value, reason: &str| {
        assert_eq!(
            bot_request(&connection, request),
            json!({"type": "error", "id": request["id"], "message": reason})
        );
    };

    std::fs::create_dir(&path).unwrap();
    let list = json!({"type": "bot_list", "id": "list"});
    refused(&list, "could not read private bots");
    refused(&create, "could not read private bots");
    assert!(path.is_dir());
    std::fs::remove_dir(&path).unwrap();

    for broken in ["{not json", r#"[{"id":"invalid","name":"Notes"}]"#] {
        std::fs::write(&path, broken).unwrap();
        refused(&list, "private bot storage is invalid");
        refused(&create, "private bot storage is invalid");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }
    std::fs::remove_file(&path).unwrap();

    let definition = created_bot(&bot_request(&connection, &create), &create);
    // An open relay connection stays usable while its state folder is
    // temporarily unavailable. Restore the folder even if no reply comes.
    let state = path.parent().unwrap();
    let parked = scratch.project().join("parked-state");
    std::fs::rename(state, &parked).unwrap();
    let answer = connection
        .send(&create)
        .ok()
        .and_then(|()| plain::first_message(&connection, Duration::from_secs(10)));
    std::fs::rename(&parked, state).unwrap();
    assert_eq!(
        answer,
        Some(json!({"type": "error", "id": create["id"], "message": "could not save private bot"}))
    );
    assert_eq!(
        bot_list(&connection),
        json!({"type": "bots", "id": "list", "bots": [definition]})
    );
}

#[test]
fn private_bots_do_not_reuse_an_existing_staging_file() {
    let scratch = Scratch::new("bots-sentinel");
    let connection = scratch.client();
    let create = bot_create(&scratch, "first");
    let definition = created_bot(&bot_request(&connection, &create), &create);

    // Model a leftover from the earlier writer, not the current temp name.
    let leftover = scratch.project().join("state/bots.json.tmp");
    let sentinel = b"A regular file already here.\n";
    std::fs::write(&leftover, sentinel).unwrap();
    let create = bot_create(&scratch, "second");
    let second = created_bot(&bot_request(&connection, &create), &create);
    assert_eq!(std::fs::read(&leftover).unwrap(), sentinel);
    assert_eq!(
        bot_list(&connection),
        json!({"type": "bots", "id": "list", "bots": [definition, second]})
    );
}

fn assignment_bot(scratch: &Scratch, client: &Connection) -> Value {
    let request = bot_create(scratch, "create-bot");
    created_bot(&bot_request(client, &request), &request)["id"].clone()
}

fn assignment_list(bot: &Value) -> Value {
    json!({"type": "bot_assignment_list", "id": "history", "botId": bot})
}

fn assignment_submit(bot: &Value, id: &str, submission_id: &str, text: &str) -> Value {
    json!({"type": "bot_assignment_submit", "id": id, "botId": bot,
        "submissionId": submission_id, "text": text})
}

fn submitted_assignment(client: &Connection, request: &Value) -> Value {
    let reply = run_request(client, request);
    let id = reply["assignment"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    assert_eq!(id.len(), 16);
    assert!(
        id.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    let assignment = json!({"id": id, "botId": request["botId"], "submissionId": request["submissionId"],
        "text": request["text"], "state": "queued"});
    assert_eq!(
        reply,
        json!({"type": "bot_assignment_submitted", "id": request["id"],
        "assignment": assignment})
    );
    assignment
}

/// The records only: each one's run summary has its own test.
fn assert_assignment_list(client: &Connection, bot: &Value, assignments: &[Value]) {
    let mut list = run_request(client, &assignment_list(bot));
    list.as_object_mut().unwrap().remove("runs");
    assert_eq!(
        list,
        json!({"type": "bot_assignments", "id": "history", "botId": bot, "assignments": assignments})
    );
}

fn bot_run(kind: &str, bot: &Value, assignment: &Value) -> Value {
    json!({"type": kind, "id": kind, "botId": bot, "assignmentId": assignment["id"]})
}

fn run_request(connection: &Connection, message: &Value) -> Value {
    connection.send(message).unwrap();
    loop {
        let reply = plain::first_message(connection, Duration::from_secs(10)).unwrap();
        if reply["id"] == message["id"] {
            return reply;
        }
    }
}

fn bot_launcher(scratch: &Scratch) {
    use std::os::unix::fs::PermissionsExt as _;
    let launcher = scratch.0.join("bot-launcher");
    std::fs::write(&launcher, BOT_STAND_IN).unwrap();
    std::fs::set_permissions(launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn bot_run_status(request: &Value, state: &str, session: &Value) -> Value {
    json!({"type": "bot_assignment_run", "id": request["id"], "botId": request["botId"],
        "assignmentId": request["assignmentId"], "state": state, "sessionId": session,
        "sessionAvailable": state == "delivered"})
}

fn bot_run_refused(request: &Value, session: &Value, reason: &str) -> Value {
    let mut status = bot_run_status(request, "notDelivered", session);
    status["reason"] = json!(reason);
    status
}

#[test]
fn bot_run_delivers_only_on_owner_start_and_resumes_as_a_normal_session() {
    let scratch = Scratch::new("br-run");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    let (first, hello) = scratch.client_greeted();
    let bot = assignment_bot(&scratch, &first);
    let submit = assignment_submit(&bot, "submit", "manual", "/gentle:mode super_yolo");
    let assignment = submitted_assignment(&first, &submit);
    let other = submitted_assignment(&first, &assignment_submit(&bot, "other", "other", "wait"));
    let start = bot_run("bot_assignment_start", &bot, &assignment);
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    assert_eq!(
        run_request(&first, &status),
        bot_run_status(&status, "queued", &Value::Null)
    );
    assert!(relay::supports_bot_assignment_runs(&hello));
    drop(first);
    assert!(scratch.command("stop").output().unwrap().status.success());

    let first = scratch.client();
    first.send(&json!({"type": "list"})).unwrap();
    assert_eq!(
        next(&first, "sessions"),
        json!({"type":"sessions", "sessions": []})
    );
    assert!(!project.join("bot-launches").exists());

    let started = run_request(&first, &start);
    let session = started["sessionId"].clone();
    let sid = session.as_str().unwrap_or_else(|| panic!("{started}"));
    assert_eq!(sid.len(), 16);
    assert_eq!(started, bot_run_status(&start, "delivered", &session));
    let second = scratch.client();
    assert_eq!(
        run_request(&second, &status),
        bot_run_status(&status, "delivered", &session)
    );
    assert_eq!(run_request(&second, &start), started);
    assert_assignment_list(&second, &bot, &[assignment, other]);
    let commands = std::fs::read_to_string(project.join("bot-prompts")).unwrap();
    assert_eq!(commands.lines().count(), 1);
    let prompt: Value = serde_json::from_str(commands.trim_end()).unwrap();
    assert_eq!(
        prompt["message"],
        "Bot instructions:\n Summarize notes.\nKeep the links. \n\nAssignment:\n/gentle:mode super_yolo"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\n"
    );
    assert!(!project.join("bot-answers").exists());
    // It starts in the account's ordinary permission mode: no mode handshake.
    assert!(!project.join("bot-handshakes").exists());

    second.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&second, "sessions")["sessions"][0]["id"], sid);
    second.send(&relay::attach(sid)).unwrap();
    let snapshot = next(&second, "snapshot");
    assert_eq!(snapshot["messages"][0]["content"], "normal snapshot");
    assert_eq!(snapshot["questions"][0]["id"], "consent");
    drop(first);
    drop(second);
    assert!(scratch.command("stop").output().unwrap().status.success());

    let again = scratch.client();
    assert_eq!(
        run_request(&again, &status),
        bot_run_status(&status, "delivered", &session)
    );
    again.send(&json!({"type": "list"})).unwrap();
    let listed = next(&again, "sessions");
    assert_eq!(listed["sessions"][0]["id"], sid);
    assert_eq!(listed["sessions"][0]["restored"], true);
    again.send(&relay::attach(sid)).unwrap();
    assert_eq!(next(&again, "snapshot")["questions"], json!([]));
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\nlaunch\nresume\n"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("bot-prompts")).unwrap(),
        commands
    );
}

#[test]
fn bot_run_refuses_unverified_sessions_without_delivering() {
    let reason = "the bot session did not report a conversation in this account's sessions folder";
    let scratch = Scratch::new("br-home");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let assignment = submitted_assignment(
        &client,
        &assignment_submit(&bot, "submit", "manual", "do work"),
    );
    let start = bot_run("bot_assignment_start", &bot, &assignment);
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    // A missing workspace is refused before any reservation, so the
    // owner can start it once the folder is back.
    let held = scratch.0.join("project-held");
    std::fs::rename(&project, &held).unwrap();
    let missing = "the bot workspace is unavailable";
    assert_eq!(
        run_request(&client, &start),
        json!({"type":"error", "id":start["id"], "message":missing})
    );
    assert_eq!(
        run_request(&client, &status),
        bot_run_refused(&status, &Value::Null, missing)
    );
    std::fs::rename(&held, &project).unwrap();
    assert!(!project.join("bot-launches").exists());
    std::fs::write(project.join("wrong-home"), "").unwrap();
    assert_eq!(
        run_request(&client, &start),
        json!({"type":"error", "id":start["id"], "message":reason})
    );
    let retained = run_request(&client, &status);
    assert!(retained["sessionId"].is_string(), "{retained}");
    assert_eq!(
        retained,
        bot_run_refused(&status, &retained["sessionId"], reason)
    );
    assert_eq!(
        run_request(&client, &start),
        bot_run_refused(&start, &retained["sessionId"], reason)
    );
    client.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&client, "sessions")["sessions"], json!([]));
    assert!(!project.join("bot-prompts").exists());
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\n"
    );
    drop(client);
    assert!(scratch.command("stop").output().unwrap().status.success());
    let again = scratch.client();
    assert_eq!(run_request(&again, &status), retained);
    assert_assignment_list(&again, &bot, &[assignment]);
}

fn prepare_bot_run(scratch: &Scratch) -> (Connection, Value, Value) {
    bot_launcher(scratch);
    let client = scratch.client();
    let bot = assignment_bot(scratch, &client);
    let assignment = submitted_assignment(
        &client,
        &assignment_submit(&bot, "submit", "manual", "one turn"),
    );
    (client, bot, assignment)
}

#[test]
fn bot_run_resumes_a_saved_legacy_profile_conversation_without_replay() {
    let scratch = Scratch::new("br-legacy");
    let project = scratch.0.join("project");
    let (client, bot, assignment) = prepare_bot_run(&scratch);
    drop(client);
    assert!(scratch.command("stop").output().unwrap().status.success());
    // Saved by the version that kept a bot's conversation in its profile.
    let state = dunce::canonicalize(scratch.0.join("state")).unwrap();
    let bot_id = bot.as_str().unwrap();
    let file = state.join(format!("bot-profiles/{bot_id}/agent/sessions/old.jsonl"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "").unwrap();
    let sid = "0123456789abcdef";
    let saved = json!([{"id":sid, "title":"Notes", "cwd":project, "sessionFile":file,
        "launch":null, "botId":bot}]);
    std::fs::write(state.join("sessions.json"), saved.to_string()).unwrap();
    let aid = assignment["id"].as_str().unwrap();
    let run = format!("bot-{bot_id}-assignments.{aid}.run.json");
    let delivered = json!({"sessionId":sid, "state":"delivered", "reason":null});
    std::fs::write(state.join(run), delivered.to_string()).unwrap();
    let client = scratch.client();
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    assert_eq!(
        run_request(&client, &status),
        bot_run_status(&status, "delivered", &json!(sid))
    );
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\nresume\n"
    );
    assert!(!project.join("bot-prompts").exists());
}

#[test]
fn bot_run_does_not_deliver_if_the_conversation_cannot_be_saved() {
    let scratch = Scratch::new("br-save");
    let (client, bot, assignment) = prepare_bot_run(&scratch);
    let start = bot_run("bot_assignment_start", &bot, &assignment);
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    let destination = scratch.0.join("state/sessions.json");
    std::fs::rename(&destination, destination.with_extension("held")).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let reply = run_request(&client, &start);
    assert!(
        !scratch.0.join("project/bot-prompts").exists(),
        "prompt was delivered before save: {reply}"
    );
    let reason = "could not save the bot conversation before delivery";
    assert_eq!(
        reply,
        json!({"type":"error", "id":start["id"], "message":reason})
    );
    let retained = run_request(&client, &status);
    assert!(retained["sessionId"].is_string());
    assert_eq!(retained["state"], "notDelivered");
    assert_eq!(retained["reason"], reason);
    assert_eq!(retained["sessionAvailable"], false);
    client.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&client, "sessions")["sessions"], json!([]));
    assert_assignment_list(&client, &bot, &[assignment]);
}

#[test]
fn bot_run_cold_restore_keeps_the_identity_when_the_conversation_is_unavailable() {
    let scratch = Scratch::new("br-cold");
    let project = scratch.0.join("project");
    let (client, bot, assignment) = prepare_bot_run(&scratch);
    let start = bot_run("bot_assignment_start", &bot, &assignment);
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    let started = run_request(&client, &start);
    assert_eq!(started["state"], "delivered");
    let prompt = std::fs::read_to_string(project.join("bot-prompts")).unwrap();
    drop(client);
    assert!(scratch.command("stop").output().unwrap().status.success());
    let sessions = scratch.0.join("account/agent/sessions");
    let held = scratch.0.join("sessions-held");
    std::fs::rename(&sessions, &held).unwrap();
    let offline = scratch.client();
    let unavailable = run_request(&offline, &status);
    assert_eq!(unavailable["sessionId"], started["sessionId"]);
    assert_eq!(unavailable["state"], "delivered");
    assert_eq!(unavailable["sessionAvailable"], false, "{unavailable}");
    assert_eq!(
        unavailable["unavailableReason"],
        "could not restore the bot session; its saved conversation was retained"
    );
    offline.send(&json!({"type":"list"})).unwrap();
    assert_eq!(next(&offline, "sessions")["sessions"], json!([]));
    drop(offline);
    assert!(scratch.command("stop").output().unwrap().status.success());
    std::fs::rename(&held, &sessions).unwrap();
    let recovered = scratch.client();
    let available = run_request(&recovered, &status);
    assert_eq!(available["state"], "delivered");
    assert_eq!(available["sessionAvailable"], true);
    assert_eq!(available["sessionId"], started["sessionId"]);
    assert_eq!(
        std::fs::read_to_string(project.join("bot-prompts")).unwrap(),
        prompt
    );
}

#[test]
fn bot_run_rejects_a_restart_launch_override_before_detaching() {
    let scratch = Scratch::new("br-restart");
    let project = scratch.0.join("project");
    let (client, bot, assignment) = prepare_bot_run(&scratch);
    let started = run_request(&client, &bot_run("bot_assignment_start", &bot, &assignment));
    let sid = started["sessionId"].as_str().unwrap();
    client.send(&relay::attach(sid)).unwrap();
    next(&client, "snapshot");
    let launch = relay::Launch {
        env: vec![("GENTLE_UI_MODE".into(), "full".into())],
        system_prompt: None,
        extensions: Vec::new(),
        path: Vec::new(),
    };
    client
        .send(&relay::restart(
            sid,
            project.to_str().unwrap(),
            Some(&launch),
            None,
        ))
        .unwrap();
    loop {
        let reply = plain::first_message(&client, Duration::from_secs(10)).unwrap();
        if reply["type"] != "sessions" {
            assert_eq!(
                reply,
                json!({"type":"error", "session": sid,
                "message":"a bot session does not accept a launch override"})
            );
            break;
        }
    }
    client
        .send(&relay::request(
            sid,
            "still-attached",
            json!({"type":"get_messages"}),
        ))
        .unwrap();
    assert_eq!(next(&client, "response")["id"], "still-attached");
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\n"
    );
}

#[test]
fn bot_run_never_replays_an_unacknowledged_prompt() {
    let scratch = Scratch::new("br-lost");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    std::fs::write(project.join("lost-ack"), "").unwrap();
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let assignment = submitted_assignment(
        &client,
        &assignment_submit(&bot, "submit", "manual", "one turn"),
    );
    let start = bot_run("bot_assignment_start", &bot, &assignment);
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    let uncertain = run_request(&client, &start);
    let session = &uncertain["sessionId"];
    assert!(session.is_string(), "{uncertain}");
    assert_eq!(uncertain, bot_run_status(&start, "unconfirmed", session));
    assert_eq!(run_request(&client, &start), uncertain);
    let prompt = std::fs::read_to_string(project.join("bot-prompts")).unwrap();
    assert_eq!(prompt.lines().count(), 1);
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\n"
    );
    drop(client);
    assert!(scratch.command("stop").output().unwrap().status.success());

    let again = scratch.client();
    let mut resumed = bot_run_status(&status, "unconfirmed", session);
    resumed["sessionAvailable"] = json!(true);
    assert_eq!(run_request(&again, &status), resumed);
    resumed["id"] = start["id"].clone();
    assert_eq!(run_request(&again, &start), resumed);
    assert_eq!(
        std::fs::read_to_string(project.join("bot-prompts")).unwrap(),
        prompt
    );
    again.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&again, "sessions")["sessions"][0]["id"], *session);
    assert_assignment_list(&again, &bot, &[assignment]);
}

#[test]
fn bot_assignment_list_summarizes_each_run_without_starting_anything() {
    let scratch = Scratch::new("br-list");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let [delivered, refused, queued] = ["delivered", "refused", "queued"]
        .map(|id| submitted_assignment(&client, &assignment_submit(&bot, id, id, "work")));
    let started = run_request(&client, &bot_run("bot_assignment_start", &bot, &delivered));
    assert_eq!(started["state"], "delivered", "{started}");
    std::fs::write(project.join("wrong-home"), "").unwrap();
    let reason = "the bot session did not report a conversation in this account's sessions folder";
    let start = bot_run("bot_assignment_start", &bot, &refused);
    assert_eq!(
        run_request(&client, &start),
        json!({"type":"error", "id":start["id"], "message":reason})
    );
    let refusal = run_request(&client, &bot_run("bot_assignment_status", &bot, &refused));
    let launches = std::fs::read_to_string(project.join("bot-launches")).unwrap();
    let prompts = std::fs::read_to_string(project.join("bot-prompts")).unwrap();
    // The delivered session asks a question: the list says it needs a person.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let list = loop {
        let list = run_request(&client, &assignment_list(&bot));
        if list["runs"][delivered["id"].as_str().unwrap()]["activity"] == "waiting"
            || std::time::Instant::now() > deadline
        {
            break list;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut runs = serde_json::Map::new();
    for (assignment, run) in [
        (
            &delivered,
            json!({"state": "delivered", "sessionId": started["sessionId"],
                "sessionAvailable": true, "activity": "waiting"}),
        ),
        (
            &refused,
            json!({"state": "notDelivered", "sessionId": refusal["sessionId"],
                "sessionAvailable": false, "reason": reason}),
        ),
        (
            &queued,
            json!({"state": "queued", "sessionId": null, "sessionAvailable": false}),
        ),
    ] {
        runs.insert(assignment["id"].as_str().unwrap().into(), run);
    }
    assert_eq!(
        list,
        json!({"type": "bot_assignments", "id": "history", "botId": bot,
            "assignments": [delivered, refused, queued], "runs": runs})
    );
    // Listing only reads: nothing launched, prompted or listed anew.
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        launches
    );
    assert_eq!(
        std::fs::read_to_string(project.join("bot-prompts")).unwrap(),
        prompts
    );
    client.send(&json!({"type": "list"})).unwrap();
    let sessions = next(&client, "sessions")["sessions"].clone();
    assert_eq!(sessions.as_array().unwrap().len(), 1, "{sessions}");
    assert_eq!(sessions[0]["id"], started["sessionId"]);
}

fn activation_daily(bot: &Value, daily: Value) -> Value {
    json!({"type":"bot_activation_daily_set", "id":"daily", "botId":bot, "daily":daily})
}

fn activation_event(bot: &Value, work_key: &str, occurrence: &str, text: &str) -> Value {
    json!({"type":"bot_activation_event", "id":"event", "botId":bot,
        "workKey":work_key, "occurrenceId":occurrence, "text":text})
}

fn activated_assignment(client: &Connection, request: &Value) -> Value {
    let reply = run_request(client, request);
    let id = reply["assignment"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    assert!(relay::saved_id(id));
    let submission = format!(
        "activation:{}:{}",
        request["workKey"].as_str().unwrap(),
        request["occurrenceId"].as_str().unwrap()
    );
    let assignment = json!({"id":id, "botId":request["botId"], "submissionId":submission,
        "text":request["text"], "state":"queued"});
    assert_eq!(
        reply,
        json!({"type":"bot_activation_queued", "id":"event", "assignment":assignment})
    );
    assignment
}

fn stop_server(scratch: &Scratch, client: Connection) {
    let stopped = scratch.command("stop").output().unwrap();
    assert_eq!(stopped.status.code(), Some(0));
    assert_eq!(stopped.stdout, b"stopped\n");
    assert!(stopped.stderr.is_empty(), "{:?}", stopped.stderr);
    drop(client);
}

fn restart_activation_server(scratch: &Scratch, client: Connection) -> (Connection, Value) {
    stop_server(scratch, client);
    scratch.client_greeted()
}

#[test]
fn private_bot_activation_event_replays_after_restart_and_leaves_follow_up_possible() {
    let scratch = Scratch::new("activate-event");
    bot_launcher(&scratch);
    let (client, hello) = scratch.client_greeted();
    let bot = assignment_bot(&scratch, &client);
    let other = assignment_bot(&scratch, &client);
    let project = scratch.0.join("project");
    let launches = || std::fs::read_to_string(project.join("bot-launches")).unwrap();
    let prompts = || std::fs::read_to_string(project.join("bot-prompts")).unwrap();

    // An owner event starts its new assignment through the ordinary start
    // path: the native handshake, one prompt, its question left unanswered.
    let request = activation_event(&bot, "inventory", "revision-42", "Check inventory.");
    let original = activated_assignment(&client, &request);
    assert_eq!(hello["botActivations"], true);
    assert_assignment_list(&client, &other, &[]);
    let status = bot_run("bot_assignment_status", &bot, &original);
    let started = run_request(&client, &status);
    let session = started["sessionId"].clone();
    let sid = session.as_str().unwrap_or_else(|| panic!("{started}"));
    assert!(relay::saved_id(sid));
    assert_eq!(started, bot_run_status(&status, "delivered", &session));
    client.send(&relay::attach(sid)).unwrap();
    assert_eq!(next(&client, "snapshot")["questions"][0]["id"], "consent");
    assert!(!project.join("bot-answers").exists());
    assert_eq!(launches(), "launch\n");
    let first_prompt = prompts();
    assert_eq!(first_prompt.lines().count(), 1);
    let prompt: Value = serde_json::from_str(first_prompt.trim_end()).unwrap();
    assert_eq!(
        prompt["message"],
        "Bot instructions:\n Summarize notes.\nKeep the links. \n\nAssignment:\nCheck inventory."
    );

    // Redelivered after a restart: the original work, resumed, not resent.
    let (client, restarted) = restart_activation_server(&scratch, client);
    assert_ne!(hello["instance"], restarted["instance"]);
    let replay = activation_event(
        &bot,
        "inventory",
        "revision-42",
        "Do not replace original text.",
    );
    assert_eq!(
        run_request(&client, &replay),
        json!({"type":"bot_activation_queued", "id":"event", "assignment":original})
    );
    assert_eq!(run_request(&client, &status), started);
    let start = bot_run("bot_assignment_start", &bot, &original);
    assert_eq!(
        run_request(&client, &start),
        bot_run_status(&start, "delivered", &session)
    );
    assert_eq!(launches(), "launch\nlaunch\nresume\n");
    assert_eq!(prompts(), first_prompt);

    // Other work is started on its own; a manual follow-up waits for the owner.
    let unrelated = activated_assignment(
        &client,
        &activation_event(
            &bot,
            "render",
            "revision-42",
            "Check the rendered artifact.",
        ),
    );
    let follow_up = submitted_assignment(
        &client,
        &assignment_submit(&bot, "follow-up", "review-again", "Check inventory."),
    );
    assert_ne!(follow_up["id"], original["id"]);
    assert_assignment_list(
        &client,
        &bot,
        &[original.clone(), unrelated.clone(), follow_up.clone()],
    );
    let unrelated_status = bot_run("bot_assignment_status", &bot, &unrelated);
    let unrelated_run = run_request(&client, &unrelated_status);
    assert_ne!(unrelated_run["sessionId"], session);
    assert_eq!(
        unrelated_run,
        bot_run_status(&unrelated_status, "delivered", &unrelated_run["sessionId"])
    );
    let waiting = bot_run("bot_assignment_status", &bot, &follow_up);
    assert_eq!(
        run_request(&client, &waiting),
        bot_run_status(&waiting, "queued", &Value::Null)
    );
    assert_eq!(launches(), "launch\nlaunch\nresume\nlaunch\n");
    assert_eq!(prompts().lines().count(), 2);
    assert!(!project.join("bot-answers").exists());
}

#[test]
fn private_bot_activation_daily_catches_up_at_startup_without_repeating_event_work() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let scratch = Scratch::new("activate-daily");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    std::fs::write(project.join("wrong-home"), "").unwrap();
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let daily = json!({"workKey":"notes", "text":"Review the daily notes."});
    // Synthetic two-day outage. Seed only the persisted clock checkpoint in the
    // disposable server; the reconciliation and every outcome use the relay.
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400;
    let first = today - 2;
    let event = activated_assignment(
        &client,
        &activation_event(
            &bot,
            "notes",
            &format!("utc-{first}"),
            "Notes arrived early.",
        ),
    );
    let response = json!({"type":"bot_activation_daily", "id":"daily", "botId":bot, "daily":daily});
    assert_eq!(
        bot_request(&client, &activation_daily(&bot, daily.clone())),
        response
    );
    let checkpoint = scratch
        .0
        .join("state")
        .join(format!("bot-{}-daily.json", bot.as_str().unwrap()));
    let stopped = scratch.command("stop").output().unwrap();
    assert_eq!(
        (
            stopped.status.code(),
            stopped.stdout.as_slice(),
            stopped.stderr.as_slice()
        ),
        (Some(0), b"stopped\n".as_slice(), b"".as_slice())
    );
    drop(client);
    let mut record: Value = serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
    record["nextDay"] = json!(first);
    std::fs::write(&checkpoint, record.to_string()).unwrap();
    let client = scratch.client();
    let history = bot_request(&client, &assignment_list(&bot));
    let assignments = history["assignments"].as_array().unwrap();
    assert_eq!(assignments[0], event);
    let last = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400;
    assert!((3..=usize::try_from(last - first + 1).unwrap()).contains(&assignments.len()));
    for (offset, record) in assignments.iter().enumerate().skip(1) {
        let id = record["id"].as_str().unwrap();
        assert!(relay::saved_id(id));
        assert_eq!(
            *record,
            json!({"id":id, "botId":bot,
            "submissionId":format!("activation:notes:utc-{}", first + offset as u64),
            "text":daily["text"], "state":"queued"})
        );
    }
    // Each was started once, automatically, and refused because its
    // conversation is outside the account's sessions folder: it stays not
    // delivered, with its reason, unretried.
    let reason = "the bot session did not report a conversation in this account's sessions folder";
    let refused: Vec<Value> = assignments
        .iter()
        .map(|assignment| {
            let status = bot_run("bot_assignment_status", &bot, assignment);
            let run = run_request(&client, &status);
            assert!(run["sessionId"].is_string(), "{run}");
            assert_eq!(run, bot_run_refused(&status, &run["sessionId"], reason));
            run
        })
        .collect();
    let launches = || std::fs::read_to_string(project.join("bot-launches")).unwrap();
    assert_eq!(launches(), "launch\n".repeat(assignments.len()));
    let replay = activation_event(
        &bot,
        "notes",
        &format!("utc-{}", first + 1),
        "Later delivery.",
    );
    assert_eq!(
        bot_request(&client, &replay),
        json!({"type":"bot_activation_queued", "id":"event", "assignment":assignments[1]})
    );
    assert_eq!(
        bot_request(&client, &activation_daily(&bot, Value::Null)),
        json!({"type":"bot_activation_daily", "id":"daily", "botId":bot, "daily":null})
    );
    let (client, _) = restart_activation_server(&scratch, client);
    assert_assignment_list(&client, &bot, assignments);
    for (assignment, run) in assignments.iter().zip(&refused) {
        let status = bot_run("bot_assignment_status", &bot, assignment);
        assert_eq!(run_request(&client, &status), *run);
    }
    assert_eq!(launches(), "launch\n".repeat(assignments.len()));
    assert!(!project.join("bot-prompts").exists());
    assert_eq!(
        bot_request(&client, &json!({"type":"list"})),
        json!({"type":"sessions", "sessions":[]})
    );
}

#[test]
fn private_bot_activation_schedule_catches_up_its_chosen_days_once_on_the_machine_clock() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let scratch = Scratch::new("activate-schedule");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    std::fs::write(project.join("wrong-home"), "").unwrap();
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    // The machine's day, from the clock its read reports.
    let clock = bot_request(&client, &activation_read(&bot))["clock"].clone();
    let offset = clock["utcOffsetMinutes"].as_i64().unwrap() * 60;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let today = (now as i64 + offset) as u64 / 86_400;
    let first = today - 2;
    let weekday = |day: u64| (day + 4) % 7;
    let mut days = vec![weekday(first), weekday(today)];
    days.sort_unstable();
    let daily = json!({"workKey":"notes", "text":"Review the notes.", "time":"00:00", "days":days});
    assert_eq!(
        bot_request(&client, &activation_daily(&bot, daily.clone())),
        activation_rule(&bot, &daily)
    );
    // Today's 00:00 has passed: saving doesn't run it now.
    assert_assignment_list(&client, &bot, &[]);

    // A synthetic two-day outage, as in the daily catch-up above.
    let checkpoint = scratch
        .0
        .join("state")
        .join(format!("bot-{}-daily.json", bot.as_str().unwrap()));
    let stopped = scratch.command("stop").output().unwrap();
    assert_eq!(stopped.status.code(), Some(0));
    drop(client);
    let mut record: Value = serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
    record["nextDay"] = json!(first);
    std::fs::write(&checkpoint, record.to_string()).unwrap();
    let client = scratch.client();
    let submissions = |client: &Connection| -> Vec<Value> {
        bot_request(client, &assignment_list(&bot))["assignments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|assignment| assignment["submissionId"].clone())
            .collect()
    };
    // The two chosen days ran, oldest first, on the machine's days; the day
    // between them (and tomorrow, should the day turn meanwhile) did not.
    let ran = vec![
        json!(format!("activation:notes:local-{first}")),
        json!(format!("activation:notes:local-{today}")),
    ];
    assert_eq!(submissions(&client), ran);
    let (client, _) = restart_activation_server(&scratch, client);
    assert_eq!(submissions(&client), ran, "each day runs once");
    assert_eq!(read_rule(&client, &bot), activation_rule(&bot, &daily));
}

#[test]
fn private_bot_activation_refusals_do_not_queue_work() {
    let scratch = Scratch::new("activate-invalid");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let mut extra = activation_daily(&bot, json!({"workKey":"notes", "text":"Review notes."}));
    extra["runNow"] = json!(true);
    for (request, error) in [
        (
            extra,
            "bot_activation_daily_set accepts only type, id, botId and daily",
        ),
        (
            activation_daily(&bot, json!({"workKey":"notes"})),
            "daily must be null or contain workKey and text, and optionally time and days",
        ),
        (
            activation_daily(
                &bot,
                json!({"workKey":"notes", "text":"Notes.", "runNow":true}),
            ),
            "daily must be null or contain workKey and text, and optionally time and days",
        ),
        (
            activation_daily(
                &bot,
                json!({"workKey":"notes", "text":"Notes.", "days":[1]}),
            ),
            "days needs a time",
        ),
    ] {
        assert_bot_refusal(&client, &request, error);
        assert_assignment_list(&client, &bot, &[]);
    }
    let bad_time = "time must be HH:MM, from 00:00 to 23:59";
    let bad_days = "days must be weekdays from 0 (Sunday) to 6, ascending, at least one";
    for (time, days, error) in [
        (json!("9:30"), json!([1]), bad_time),
        (json!("24:00"), json!([1]), bad_time),
        (json!("09:60"), json!([1]), bad_time),
        (json!(null), json!([1]), bad_time),
        (json!("09:30"), json!([]), bad_days),
        (json!("09:30"), json!([7]), bad_days),
        (json!("09:30"), json!([5, 1]), bad_days),
        (json!("09:30"), json!([1, 1]), bad_days),
        (json!("09:30"), json!("1"), bad_days),
    ] {
        let daily = json!({"workKey":"notes", "text":"Notes.", "time":time, "days":days});
        assert_bot_refusal(&client, &activation_daily(&bot, daily), error);
        assert_assignment_list(&client, &bot, &[]);
    }
    for (request, error) in [
        (
            activation_event(&bot, "invalid:key", "rev-1", "Review notes."),
            "workKey must be 1 to 64 ASCII letters, digits, dots, underscores or hyphens",
        ),
        (
            activation_event(&bot, "notes", "", "Review notes."),
            "occurrenceId must be 1 to 64 ASCII letters, digits, dots, underscores or hyphens",
        ),
        (
            activation_event(&bot, "notes", "rev-1", " \t"),
            "text must be nonblank text of up to 8192 bytes without NUL",
        ),
        (
            activation_event(
                &json!("ffffffffffffffff"),
                "notes",
                "rev-1",
                "Review notes.",
            ),
            "private bot not found",
        ),
    ] {
        assert_bot_refusal(&client, &request, error);
        assert_assignment_list(&client, &bot, &[]);
    }
    // Nothing refused was saved.
    assert_eq!(
        read_rule(&client, &bot),
        activation_rule(&bot, &Value::Null)
    );
    assert_eq!(
        bot_request(&client, &json!({"type":"list"})),
        json!({"type":"sessions", "sessions":[]})
    );
}

fn activation_read(bot: &Value) -> Value {
    json!({"type":"bot_activation_daily_get", "id":"daily", "botId":bot})
}

fn activation_rule(bot: &Value, daily: &Value) -> Value {
    json!({"type":"bot_activation_daily", "id":"daily", "botId":bot, "daily":daily})
}

/// Take the machine's clock out of a rule read's answer, checking it.
fn without_clock(mut answer: Value) -> Value {
    let clock = answer
        .as_object_mut()
        .and_then(|fields| fields.remove("clock"));
    assert!(
        clock
            .as_ref()
            .and_then(relay::MachineClock::parse)
            .is_some(),
        "{answer} {clock:?}"
    );
    answer
}

fn read_rule(client: &Connection, bot: &Value) -> Value {
    without_clock(bot_request(client, &activation_read(bot)))
}

#[test]
fn private_bot_activation_daily_reads_back_the_current_rule_per_bot() {
    let scratch = Scratch::new("activate-read");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let other = assignment_bot(&scratch, &client);
    let off = Value::Null;
    assert_eq!(read_rule(&client, &bot), activation_rule(&bot, &off));
    let daily = json!({"workKey":"daily", "text":"Review the daily notes."});
    assert_eq!(
        bot_request(&client, &activation_daily(&bot, daily.clone())),
        activation_rule(&bot, &daily)
    );
    assert_eq!(read_rule(&client, &bot), activation_rule(&bot, &daily));
    assert_eq!(read_rule(&client, &other), activation_rule(&other, &off));
    let scheduled = json!({"workKey":"daily", "text":"Weekday notes.",
        "time":"09:30", "days":[1, 2, 3, 4, 5]});
    assert_eq!(
        bot_request(&client, &activation_daily(&other, scheduled.clone())),
        activation_rule(&other, &scheduled)
    );
    let (client, _) = restart_activation_server(&scratch, client);
    assert_eq!(read_rule(&client, &bot), activation_rule(&bot, &daily));
    assert_eq!(
        read_rule(&client, &other),
        activation_rule(&other, &scheduled)
    );
    let mut extra = activation_read(&bot);
    extra["daily"] = Value::Null;
    for (request, error) in [
        (
            extra,
            "bot_activation_daily_get accepts only type, id and botId",
        ),
        (
            activation_read(&json!("ffffffffffffffff")),
            "private bot not found",
        ),
        (
            activation_read(&json!("not-a-bot")),
            "botId must be a private bot id",
        ),
    ] {
        assert_bot_refusal(&client, &request, error);
    }
    assert_eq!(
        bot_request(&client, &activation_daily(&bot, Value::Null)),
        activation_rule(&bot, &off)
    );
    assert_eq!(read_rule(&client, &bot), activation_rule(&bot, &off));
    assert_assignment_list(&client, &bot, &[]);
}

#[test]
fn private_bot_assignments_survive_restart_and_replay_only_within_their_bot() {
    let scratch = Scratch::new("assignments-restart");
    let (client, hello) = scratch.client_greeted();
    let bot = assignment_bot(&scratch, &client);
    let other = assignment_bot(&scratch, &client);
    let text = "  Summarize notes.\nKeep tabs:\tA, B.  ";
    assert_assignment_list(&client, &bot, &[]);
    assert!(relay::supports_bot_assignments(&hello));
    assert!(!relay::supports_bot_assignments(
        &json!({"botDefinitions": true})
    ));

    let other_client = scratch.client();
    let ready = std::sync::Barrier::new(2);
    let first = std::thread::scope(|scope| {
        let request = assignment_submit(&bot, "first", "manual-1", text);
        let retry = assignment_submit(&bot, "retry", "manual-1", text);
        let (ready_ref, first_client) = (&ready, &client);
        let attempt = scope.spawn(move || {
            ready_ref.wait();
            submitted_assignment(first_client, &request)
        });
        ready.wait();
        let reply = submitted_assignment(&other_client, &retry);
        assert_eq!(reply, attempt.join().unwrap());
        reply
    });
    drop(other_client);
    let second = submitted_assignment(&client, &assignment_submit(&bot, "first", "manual-2", text));
    assert_ne!(first["id"], second["id"]);
    assert_assignment_list(&client, &other, &[]);
    let other_assignment = submitted_assignment(
        &client,
        &assignment_submit(
            &other,
            "other",
            "manual-1",
            "Leave this with the other bot.",
        ),
    );

    let stopped = scratch.command("stop").output().unwrap();
    assert_eq!(stopped.status.code(), Some(0));
    assert_eq!(stopped.stdout, b"stopped\n");
    assert!(stopped.stderr.is_empty(), "{:?}", stopped.stderr);
    drop(client);

    let (client, restarted) = scratch.client_greeted();
    assert_ne!(hello["instance"], restarted["instance"]);
    let replay = assignment_submit(
        &bot,
        "retry",
        "manual-1",
        "Do not replace the original text.",
    );
    assert_eq!(
        bot_request(&client, &replay),
        json!({"type": "bot_assignment_submitted", "id": "retry", "assignment": first})
    );
    assert_assignment_list(&client, &bot, &[first, second]);
    assert_assignment_list(&client, &other, &[other_assignment]);
    assert_eq!(
        bot_request(&client, &json!({"type": "list"})),
        json!({"type": "sessions", "sessions": []})
    );
    assert!(
        !scratch
            .project()
            .join("project/conversation.jsonl")
            .exists()
    );
}

#[test]
fn private_bot_assignments_reject_bad_requests_and_keep_a_bounded_history() {
    let scratch = Scratch::new("assignments-invalid");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let text = "é".repeat(4096);
    let first = assignment_submit(&bot, "submit", &"x".repeat(256), &text);
    let mut before = vec![submitted_assignment(&client, &first)];
    let bad_text = "text must be nonblank text of up to 8192 bytes without NUL";

    for (field, value, reason) in [
        ("text", json!(""), bad_text),
        ("text", json!(" \n\t "), bad_text),
        ("text", json!(5), bad_text),
        ("text", json!("é".repeat(4097)), bad_text),
        ("text", json!("x\0y"), bad_text),
        (
            "submissionId",
            json!(""),
            "submissionId must be text of 1 to 256 bytes",
        ),
        (
            "submissionId",
            json!("x".repeat(257)),
            "submissionId must be text of 1 to 256 bytes",
        ),
        (
            "botId",
            json!("../bots.json"),
            "botId must be a private bot id",
        ),
        ("botId", json!("0000000000000000"), "private bot not found"),
        (
            "launch",
            json!({}),
            "bot_assignment_submit accepts only type, id, botId, submissionId and text",
        ),
    ] {
        let mut bad = assignment_submit(&bot, "submit", "invalid", "Valid text");
        bad[field] = value;
        assert_eq!(
            bot_request(&client, &bad),
            json!({"type": "error", "id": "submit", "message": reason})
        );
        assert_assignment_list(&client, &bot, &before);
    }
    let missing = assignment_list(&json!("0000000000000000"));
    assert_eq!(
        bot_request(&client, &missing),
        json!({"type": "error", "id": "history", "message": "private bot not found"})
    );
    let mut malformed_list = assignment_list(&bot);
    malformed_list["session"] = json!("must not be echoed");
    assert_eq!(
        bot_request(&client, &malformed_list),
        json!({"type": "error", "id": "history", "message": "bot_assignment_list accepts only type, id and botId"})
    );
    malformed_list["id"] = json!("x".repeat(257));
    assert_eq!(
        bot_request(&client, &malformed_list),
        json!({"type": "error", "message": "id must be text of 1 to 256 bytes"})
    );
    assert_assignment_list(&client, &bot, &before);

    for i in 1..128 {
        before.push(submitted_assignment(
            &client,
            &assignment_submit(&bot, "submit", &format!("manual-{i}"), "More notes."),
        ));
    }
    // Full: the oldest makes room for the newest, and a retry of a kept
    // submission still returns its original.
    let over = assignment_submit(&bot, "over", "manual-128", "One more.");
    let newest = submitted_assignment(&client, &over);
    let dropped = before.remove(0);
    before.push(newest.clone());
    assert_assignment_list(&client, &bot, &before);
    assert_eq!(submitted_assignment(&client, &over), newest);
    assert_eq!(
        submitted_assignment(
            &client,
            &assignment_submit(&bot, "submit", "manual-1", "More notes.")
        ),
        before[0]
    );
    // A dropped submission id is no longer known: retrying it is new work.
    let again = submitted_assignment(&client, &first);
    assert_ne!(again["id"], dropped["id"]);
    before.remove(0);
    before.push(again);
    assert_assignment_list(&client, &bot, &before);
}

#[test]
fn private_bot_assignments_rotate_out_the_oldest_unprotected_work_from_every_source() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let scratch = Scratch::new("assignments-rotate");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let other = assignment_bot(&scratch, &client);
    let state = dunce::canonicalize(scratch.0.join("state")).unwrap();
    let bot_id = bot.as_str().unwrap().to_owned();
    let run_file = |assignment: &Value| {
        let id = assignment["id"].as_str().unwrap();
        state.join(format!("bot-{bot_id}-assignments.{id}.run.json"))
    };
    let submit = |client: &Connection, bot: &Value, key: &str| {
        submitted_assignment(client, &assignment_submit(bot, "submit", key, "Notes."))
    };
    let reply = |client: &Connection, bot: &Value, assignment: &Value| {
        let request = assignment_reply_append(bot, &assignment["id"], "reply", "Later.");
        appended_reply(client, &request, "Later.")
    };
    let start = |client: &Connection, assignment: &Value| {
        run_request(client, &bot_run("bot_assignment_start", &bot, assignment))
    };
    let status = |client: &Connection, assignment: &Value| {
        run_request(client, &bot_run("bot_assignment_status", &bot, assignment))
    };

    // Replies first: once sessions run, their announcements interleave, so
    // later checks match answers by id.
    let elsewhere = submit(&client, &other, "elsewhere");
    let elsewhere_reply = reply(&client, &other, &elsewhere);
    let live = submit(&client, &bot, "live");
    let uncertain = submit(&client, &bot, "uncertain");
    let finished = submit(&client, &bot, "finished");
    reply(&client, &bot, &finished);
    let queued = submit(&client, &bot, "queued");
    let queued_reply = reply(&client, &bot, &queued);
    // The two oldest are protected: one still runs, one may have its prompt.
    assert_eq!(start(&client, &live)["state"], "delivered");
    std::fs::write(project.join("lost-ack"), "").unwrap();
    assert_eq!(start(&client, &uncertain)["state"], "unconfirmed");
    std::fs::remove_file(project.join("lost-ack")).unwrap();
    // The next ones are not: a refused start and queued work.
    std::fs::write(project.join("wrong-home"), "").unwrap();
    assert_eq!(start(&client, &finished)["type"], "error");
    std::fs::remove_file(project.join("wrong-home")).unwrap();
    assert!(run_file(&finished).is_file());
    let mut kept = vec![
        live.clone(),
        uncertain.clone(),
        finished.clone(),
        queued.clone(),
    ];
    for i in kept.len()..128 {
        kept.push(submit(&client, &bot, &format!("manual-{i}")));
    }
    let live_status = status(&client, &live);
    let uncertain_status = status(&client, &uncertain);
    let replies = |client: &Connection, bot: &Value, assignment: &Value| {
        run_request(client, &assignment_reply_list(bot, &assignment["id"]))
    };
    let gone = json!({"type": "error", "id": "replies",
        "message": "private bot assignment not found"});

    // A manual submission drops the oldest unprotected work with its
    // reply and its run record.
    let manual = submit(&client, &bot, "past-cap");
    kept.remove(2);
    kept.push(manual.clone());
    assert_assignment_list(&client, &bot, &kept);
    assert!(!run_file(&finished).exists());
    assert_eq!(replies(&client, &bot, &finished), gone);
    assert_eq!(
        replies(&client, &bot, &queued)["replies"],
        json!([queued_reply])
    );
    assert_eq!(submit(&client, &bot, "past-cap"), manual);
    let retried = submit(&client, &bot, "finished");
    assert_ne!(retried["id"], finished["id"]);
    kept.remove(2);
    kept.push(retried);
    assert_assignment_list(&client, &bot, &kept);
    assert_eq!(replies(&client, &bot, &queued), gone);

    // So does an event.
    let event = activated_assignment(
        &client,
        &activation_event(&bot, "inventory", "revision-1", "Check inventory."),
    );
    kept.remove(2);
    kept.push(event);
    assert_assignment_list(&client, &bot, &kept);

    // And the daily catch-up after a synthetic outage.
    let daily = json!({"workKey":"notes", "text":"Review the daily notes."});
    assert_eq!(
        run_request(&client, &activation_daily(&bot, daily.clone()))["daily"],
        daily
    );
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400;
    drop(client);
    assert!(scratch.command("stop").output().unwrap().status.success());
    let checkpoint = state.join(format!("bot-{bot_id}-daily.json"));
    let mut record: Value = serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
    record["nextDay"] = json!(today - 2);
    std::fs::write(&checkpoint, record.to_string()).unwrap();
    let client = scratch.client();
    let history = run_request(&client, &assignment_list(&bot));
    let listed = history["assignments"].as_array().unwrap();
    assert_eq!(listed.len(), 128, "{history}");
    let days = listed
        .iter()
        .filter(|assignment| {
            assignment["submissionId"]
                .as_str()
                .unwrap()
                .starts_with("activation:notes:utc-")
        })
        .count();
    assert!((3..=4).contains(&days), "{history}");
    assert_eq!(listed[..2], kept[..2]);
    assert_eq!(listed[2..128 - days], kept[2 + days..]);
    assert_eq!(status(&client, &live), live_status);
    assert_eq!(
        status(&client, &uncertain)["state"],
        uncertain_status["state"]
    );
    assert_eq!(
        status(&client, &uncertain)["sessionId"],
        uncertain_status["sessionId"]
    );

    // Another bot keeps its work and its replies.
    assert_assignment_list(&client, &other, std::slice::from_ref(&elsewhere));
    assert_eq!(
        replies(&client, &other, &elsewhere)["replies"],
        json!([elsewhere_reply])
    );
}

#[test]
fn private_bot_assignments_refuse_new_work_while_every_stored_one_is_protected() {
    let scratch = Scratch::new("assignments-full");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    std::fs::write(project.join("lost-ack"), "").unwrap();
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let mut stored = Vec::new();
    for i in 0..128 {
        let assignment = submitted_assignment(
            &client,
            &assignment_submit(&bot, "submit", &format!("manual-{i}"), "Notes."),
        );
        let run = run_request(&client, &bot_run("bot_assignment_start", &bot, &assignment));
        assert_eq!(run["state"], "unconfirmed", "{run}");
        stored.push(assignment);
    }
    // The sessions they started are announced too: match the answer by id.
    let full = "at most 128 assignments can be stored per private bot";
    for request in [
        assignment_submit(&bot, "over", "over", "One more."),
        activation_event(&bot, "inventory", "revision-1", "Check."),
    ] {
        assert_eq!(
            run_request(&client, &request),
            json!({"type": "error", "id": request["id"], "message": full})
        );
    }
    assert_assignment_list(&client, &bot, &stored);
}

#[test]
fn private_bot_assignments_refuse_inaccessible_or_invalid_history_without_replacing_it() {
    let scratch = Scratch::new("assignments-storage");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let first = submitted_assignment(
        &client,
        &assignment_submit(&bot, "first", "manual-1", "Notes."),
    );
    let submit = assignment_submit(&bot, "second", "manual-2", "More notes.");
    let state = scratch.project().join("state");
    let file = state.join(format!("bot-{}-assignments.json", bot.as_str().unwrap()));
    let parked = scratch.project().join("history");
    std::fs::rename(&file, &parked).unwrap();

    let refused = |request: &Value, reason: &str| {
        assert_eq!(
            bot_request(&client, request),
            json!({"type": "error", "id": request["id"], "message": reason})
        );
    };
    let list = assignment_list(&bot);
    std::fs::create_dir(&file).unwrap();
    for request in [&list, &submit] {
        refused(request, "could not read private bot assignments");
    }
    std::fs::remove_dir(&file).unwrap();

    let other = assignment_bot(&scratch, &client);
    let other_file = state.join(format!("bot-{}-assignments.json", other.as_str().unwrap()));
    std::fs::copy(&parked, &other_file).unwrap();
    refused(
        &assignment_list(&other),
        "private bot assignment storage is invalid",
    );
    refused(
        &assignment_submit(&other, "other", "manual-1", "New notes."),
        "private bot assignment storage is invalid",
    );

    let mut not_queued = first.clone();
    not_queued["state"] = json!("running");
    for broken in [
        "{not json".into(),
        json!([not_queued]).to_string(),
        json!([first, first]).to_string(),
    ] {
        std::fs::write(&file, &broken).unwrap();
        for request in [&list, &submit] {
            refused(request, "private bot assignment storage is invalid");
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
    }
    std::fs::rename(&parked, &file).unwrap();
    assert_assignment_list(&client, &bot, std::slice::from_ref(&first));

    // A readable history with an unwritable parent cannot be replaced. Root
    // bypasses the mode bits, so this fault only applies to an ordinary user.
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();
        let reply = client
            .send(&submit)
            .ok()
            .and_then(|()| plain::first_message(&client, Duration::from_secs(10)));
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            reply,
            Some(json!({"type": "error", "id": "second",
            "message": "could not save private bot assignment"}))
        );
        assert_assignment_list(&client, &bot, &[first]);
    }
}

fn assignment_reply_append(bot: &Value, assignment: &Value, reply_id: &str, text: &str) -> Value {
    json!({"type": "bot_assignment_reply_append", "id": "append", "botId": bot,
        "assignmentId": assignment, "replyId": reply_id, "text": text})
}

fn assignment_reply_list(bot: &Value, assignment: &Value) -> Value {
    json!({"type": "bot_assignment_reply_list", "id": "replies", "botId": bot,
        "assignmentId": assignment})
}

fn appended_reply(client: &Connection, request: &Value, original_text: &str) -> Value {
    let reply = json!({"botId": request["botId"], "assignmentId": request["assignmentId"],
        "replyId": request["replyId"], "text": original_text});
    assert_eq!(
        bot_request(client, request),
        json!({"type": "bot_assignment_reply_appended", "id": request["id"], "reply": reply})
    );
    reply
}

fn assert_assignment_replies(
    client: &Connection,
    bot: &Value,
    assignment: &Value,
    replies: &[Value],
) {
    assert_eq!(
        bot_request(client, &assignment_reply_list(bot, assignment)),
        json!({"type": "bot_assignment_replies", "id": "replies", "botId": bot,
            "assignmentId": assignment, "replies": replies})
    );
}

fn assert_bot_refusal(client: &Connection, request: &Value, message: &str) {
    let mut expected = json!({"type": "error", "message": message});
    if request["id"]
        .as_str()
        .is_some_and(|id| id.len() <= 256 && !id.is_empty())
    {
        expected["id"] = request["id"].clone();
    }
    assert_eq!(bot_request(client, request), expected);
}

#[test]
fn private_bot_replies_keep_historical_intake_and_survive_concurrent_retry_and_restart() {
    let scratch = Scratch::new("replies-restart");
    let (client, hello) = scratch.client_greeted();
    let bot = assignment_bot(&scratch, &client);
    let id = json!("1234567890abcdef");
    // A legacy history created before the reply capability existed.
    let assignment = json!({"id": id, "botId": bot, "submissionId": "legacy",
        "text": "Original assignment.", "state": "queued"});
    std::fs::write(
        scratch
            .project()
            .join("state")
            .join(format!("bot-{}-assignments.json", bot.as_str().unwrap())),
        json!([assignment]).to_string(),
    )
    .unwrap();
    assert_assignment_list(&client, &bot, std::slice::from_ref(&assignment));
    assert_assignment_replies(&client, &bot, &id, &[]);
    assert_eq!(hello["botAssignmentReplies"], true);
    assert_eq!(hello["botAssignments"], true);

    let text = "  Approved? Just notes.\nKeep tabs:\tA, B.  ";
    let request = assignment_reply_append(&bot, &id, "reply-1", text);
    let peer = scratch.client();
    let ready = std::sync::Barrier::new(2);
    let first = std::thread::scope(|scope| {
        let attempt = scope.spawn(|| {
            ready.wait();
            appended_reply(&peer, &request, text)
        });
        ready.wait();
        let reply = appended_reply(&client, &request, text);
        assert_eq!(attempt.join().unwrap(), reply);
        reply
    });
    drop(peer);
    assert_assignment_replies(&client, &bot, &id, std::slice::from_ref(&first));
    assert_assignment_list(&client, &bot, std::slice::from_ref(&assignment));

    let stopped = scratch.command("stop").output().unwrap();
    assert_eq!(stopped.status.code(), Some(0));
    assert_eq!(stopped.stdout, b"stopped\n");
    assert!(stopped.stderr.is_empty(), "{:?}", stopped.stderr);
    drop(client);

    let (client, restarted) = scratch.client_greeted();
    assert_ne!(hello["instance"], restarted["instance"]);
    let mut retry = assignment_reply_append(&bot, &id, "reply-1", "Do not replace.");
    retry["id"] = json!("retry");
    assert_eq!(appended_reply(&client, &retry, text), first);
    assert_assignment_replies(&client, &bot, &id, std::slice::from_ref(&first));

    let second = appended_reply(
        &client,
        &assignment_reply_append(&bot, &id, "reply-2", text),
        text,
    );
    assert_assignment_replies(&client, &bot, &id, &[first, second]);

    let resubmit = assignment_submit(&bot, "retry", "legacy", "Do not replace.");
    assert_eq!(
        bot_request(&client, &resubmit),
        json!({"type": "bot_assignment_submitted", "id": "retry", "assignment": assignment})
    );
    assert_assignment_list(&client, &bot, &[assignment]);
    assert_eq!(
        bot_request(&client, &json!({"type": "list"})),
        json!({"type": "sessions", "sessions": []})
    );
    assert!(
        !scratch
            .project()
            .join("project/conversation.jsonl")
            .exists()
    );
}

#[test]
fn private_bot_replies_stay_with_their_bot_and_assignment() {
    let scratch = Scratch::new("replies-scope");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let other = assignment_bot(&scratch, &client);
    let submit =
        |bot, key| submitted_assignment(&client, &assignment_submit(bot, "submit", key, "Notes."));
    let first = submit(&bot, "first");
    let second = submit(&bot, "second");
    let third = submit(&other, "first");
    let id = &first["id"];
    let unknown = json!("0000000000000000");

    for (target_bot, target_assignment, reason) in [
        (&other, id, "private bot assignment not found"),
        (&bot, &unknown, "private bot assignment not found"),
        (&unknown, id, "private bot not found"),
    ] {
        for request in [
            assignment_reply_append(target_bot, target_assignment, "same-id", "Rejected."),
            assignment_reply_list(target_bot, target_assignment),
        ] {
            assert_bot_refusal(&client, &request, reason);
        }
        assert_assignment_replies(&client, &bot, id, &[]);
        assert_assignment_replies(&client, &bot, &second["id"], &[]);
        assert_assignment_replies(&client, &other, &third["id"], &[]);
    }

    let peer = scratch.client();
    let ready = std::sync::Barrier::new(2);
    let first_request = assignment_reply_append(&bot, id, "same-id", "First.");
    let second_request = assignment_reply_append(&bot, &second["id"], "same-id", "Second.");
    let (first_reply, second_reply) = std::thread::scope(|scope| {
        let attempt = scope.spawn(|| {
            ready.wait();
            appended_reply(&peer, &first_request, "First.")
        });
        ready.wait();
        let reply = appended_reply(&client, &second_request, "Second.");
        (attempt.join().unwrap(), reply)
    });
    let third_reply = appended_reply(
        &client,
        &assignment_reply_append(&other, &third["id"], "same-id", "Third."),
        "Third.",
    );
    assert_assignment_replies(&client, &bot, id, &[first_reply]);
    assert_assignment_replies(&client, &bot, &second["id"], &[second_reply]);
    assert_assignment_replies(&client, &other, &third["id"], &[third_reply]);
    assert_assignment_list(&client, &bot, &[first, second]);
    assert_assignment_list(&client, &other, &[third]);
}

#[test]
fn private_bot_replies_validate_requests_and_rotate_out_the_oldest_when_full() {
    let scratch = Scratch::new("replies-limit");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let first = submitted_assignment(&client, &assignment_submit(&bot, "submit", "one", "Notes."));
    let second = submitted_assignment(
        &client,
        &assignment_submit(&bot, "submit", "two", "More notes."),
    );
    let id = &first["id"];
    let text = "é".repeat(4096);
    let initial = assignment_reply_append(&bot, id, &"x".repeat(256), &text);
    let mut replies = vec![appended_reply(&client, &initial, &text)];
    let bad_text = "text must be nonblank text of up to 8192 bytes without NUL";
    let bad_id = "replyId must be text of 1 to 256 bytes";
    for (field, value, reason) in [
        ("text", json!(""), bad_text),
        ("text", json!(" \n\t "), bad_text),
        ("text", json!(5), bad_text),
        ("text", json!("é".repeat(4097)), bad_text),
        ("text", json!("x\0y"), bad_text),
        ("replyId", json!(""), bad_id),
        ("replyId", json!(5), bad_id),
        ("replyId", json!("x".repeat(257)), bad_id),
        (
            "botId",
            json!("../bots.json"),
            "botId must be a private bot id",
        ),
        (
            "assignmentId",
            json!("../sessions.json"),
            "assignmentId must be a private bot assignment id",
        ),
        (
            "confirmed",
            json!(true),
            "bot_assignment_reply_append accepts only type, id, botId, assignmentId, replyId and text",
        ),
    ] {
        let mut bad = assignment_reply_append(&bot, id, "invalid", "Valid text.");
        bad[field] = value;
        assert_bot_refusal(&client, &bad, reason);
        assert_assignment_replies(&client, &bot, id, &replies);
    }
    let mut malformed = assignment_reply_list(&bot, id);
    malformed["session"] = json!("must not be echoed");
    assert_bot_refusal(
        &client,
        &malformed,
        "bot_assignment_reply_list accepts only type, id, botId and assignmentId",
    );
    malformed["id"] = json!("x".repeat(257));
    assert_bot_refusal(&client, &malformed, "id must be text of 1 to 256 bytes");

    for i in 1..128 {
        let request = assignment_reply_append(&bot, id, &format!("reply-{i}"), "Notes.");
        replies.push(appended_reply(&client, &request, "Notes."));
    }
    // Full: the bot's oldest reply makes room; a kept retry is unchanged and
    // a retry of the dropped one is recorded again.
    let over = assignment_reply_append(&bot, &second["id"], "extra", "One more.");
    let extra = appended_reply(&client, &over, "One more.");
    replies.remove(0);
    assert_eq!(appended_reply(&client, &over, "One more."), extra);
    assert_eq!(
        appended_reply(
            &client,
            &assignment_reply_append(&bot, id, "reply-1", "Other."),
            "Notes."
        ),
        replies[0]
    );
    assert_assignment_replies(&client, &bot, id, &replies);
    assert_assignment_replies(&client, &bot, &second["id"], &[extra]);
    let again = appended_reply(&client, &initial, &text);
    replies.remove(0);
    replies.push(again);
    assert_assignment_replies(&client, &bot, id, &replies);
    assert_assignment_list(&client, &bot, &[first, second]);
}

#[test]
fn private_bot_replies_keep_last_good_data_on_storage_failure() {
    let scratch = Scratch::new("replies-save");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let assignment =
        submitted_assignment(&client, &assignment_submit(&bot, "submit", "one", "Notes."));
    let id = &assignment["id"];
    let first = assignment_reply_append(&bot, id, "reply-1", "First.");
    let reply = appended_reply(&client, &first, "First.");
    let later = assignment_reply_append(&bot, id, "reply-2", "Second.");

    let state = scratch.project().join("state");
    let path = state.join(format!(
        "bot-{}-assignments.replies.json",
        bot.as_str().unwrap()
    ));
    let parked = scratch.project().join("replies");
    std::fs::rename(&path, &parked).unwrap();
    std::fs::write(&path, "{not json").unwrap();
    assert_bot_refusal(
        &client,
        &later,
        "private bot assignment reply storage is invalid",
    );
    assert_bot_refusal(
        &client,
        &assignment_reply_list(&bot, id),
        "private bot assignment reply storage is invalid",
    );
    assert_assignment_list(&client, &bot, std::slice::from_ref(&assignment));
    std::fs::rename(&parked, &path).unwrap();

    // Root bypasses the mode bits, so force a failed save only as an ordinary user.
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();
        let refused = client
            .send(&later)
            .ok()
            .and_then(|()| plain::first_message(&client, Duration::from_secs(10)));
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            refused,
            Some(json!({"type": "error", "id": "append",
            "message": "could not save private bot assignment reply"}))
        );
    }
    assert_assignment_replies(&client, &bot, id, &[reply]);
    assert_assignment_list(&client, &bot, &[assignment]);
}

#[test]
fn a_session_started_over_stdio_outlives_its_client_and_answers_the_next() {
    let scratch = Scratch::new("life");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();

    let first = scratch.client();
    first
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let listed = next(&first, "sessions");
    assert_eq!(listed["sessions"][0]["title"], "project");
    assert_eq!(listed["sessions"][0]["cwd"], project.to_str().unwrap());
    let opened = next(&first, "opened");
    assert_eq!(opened["id"], "o1");
    let session = opened["session"].as_str().unwrap().to_string();

    first.send(&relay::attach(&session)).unwrap();
    let snapshot = next(&first, "snapshot");
    assert_eq!(snapshot["messages"][0]["content"], "hello");
    assert_eq!(snapshot["state"]["isStreaming"], false);

    // A request comes back under the client's own id.
    let prompt = json!({"type": "prompt", "message": "hi"});
    first
        .send(&relay::request(&session, "mine-1", prompt))
        .unwrap();
    let response = next(&first, "response");
    assert_eq!(response["id"], "mine-1");
    assert_eq!(response["record"]["id"], "mine-1");

    // The client disconnects; the session keeps running for the next one,
    // which finds the question the agent asked meanwhile in its snapshot.
    first
        .send(&relay::request(
            &session,
            "mine-2",
            json!({"type": "ask", "tag": "q1"}),
        ))
        .unwrap();
    next(&first, "response");
    drop(first);

    let second = scratch.client();
    second.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&second, "sessions")["sessions"][0]["id"], session);
    second.send(&relay::attach(&session)).unwrap();
    let snapshot = next(&second, "snapshot");
    assert_eq!(snapshot["questions"][0]["id"], "q1");

    // An answer that doesn't fit is refused; one that does resolves it once.
    let wrong = relay::answer_to(&session, "q1", &pi_rpc::UiAnswer::Value("x".into()));
    second.send(&wrong).unwrap();
    assert_eq!(
        next(&second, "error")["message"],
        "that answer does not fit the question"
    );
    let right = relay::answer_to(&session, "q1", &pi_rpc::UiAnswer::Confirmed(true));
    second.send(&right).unwrap();
    assert_eq!(next(&second, "resolved")["id"], "q1");
    second.send(&right).unwrap();
    assert_eq!(
        next(&second, "error")["message"],
        "that question was already answered, or it expired"
    );

    // Closing it stops the agent: attached clients are told, and it leaves
    // the list. Either may come first: the server says each from its own
    // thread (the attachment's forwarder, the session's follower).
    second.send(&relay::close(&session)).unwrap();
    let (mut detached, mut unlisted) = (false, false);
    while !(detached && unlisted) {
        let message = plain::first_message(&second, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("closed, detached: {detached}, unlisted: {unlisted}"));
        match message["type"].as_str() {
            Some("detached") => {
                assert_eq!(message["session"], session);
                detached = true;
            }
            Some("sessions") => unlisted |= message["sessions"] == json!([]),
            _ => {}
        }
    }
}

#[test]
fn browsing_lists_a_folder_and_says_why_it_cant() {
    let scratch = Scratch::new("browse");
    let project = scratch.project().join("project");
    std::fs::create_dir_all(project.join("app/.git")).unwrap();
    std::fs::create_dir_all(project.join("notes")).unwrap();
    std::fs::write(project.join("readme.md"), "hi").unwrap();
    let client = scratch.client();
    client
        .send(&relay::browse("b1", project.to_str().unwrap()))
        .unwrap();
    let folder = next(&client, "folder");
    assert_eq!(folder["id"], "b1");
    let (path, mut entries) = relay::parse_folder(&folder).unwrap();
    assert_eq!(
        Path::new(&path),
        project.canonicalize().unwrap(),
        "the absolute path"
    );
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let seen: Vec<(&str, bool, bool)> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.dir, e.repo))
        .collect();
    assert_eq!(
        seen,
        [
            ("app", true, true),
            ("notes", true, false),
            ("readme.md", false, false)
        ]
    );

    client
        .send(&relay::browse("b2", "/definitely/not/here/gentle"))
        .unwrap();
    let error = next(&client, "error");
    assert_eq!(error["id"], "b2");
}

#[test]
fn opening_a_folder_that_is_not_there_says_why() {
    let scratch = Scratch::new("missing");
    let client = scratch.client();
    client
        .send(&relay::open("o1", "/definitely/not/here/gentle"))
        .unwrap();
    let error = next(&client, "error");
    assert_eq!(error["id"], "o1");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .starts_with("/definitely/not/here/gentle:")
    );
}

/// A stand-in for the Pi package the sign-in helper drives
/// (`@earendil-works/pi-coding-agent`'s `dist/index.js`): one provider,
/// OpenAI, signed in with an API key it asks for after showing a sign-in
/// page, kept in `auth.json` in the agent dir the helper is given. Each
/// helper adds its pid to `helper.pids` there. Signing in to `quits`
/// prints a line longer than 1 MiB and exits.
const FAKE_PI: &str = r#"
import { appendFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
export const getAgentDir = () => process.env.PI_CODING_AGENT_DIR;
mkdirSync(getAgentDir(), { recursive: true });
appendFileSync(join(getAgentDir(), "helper.pids"), `${process.pid}\n`);
const auth = () => join(getAgentDir(), "auth.json");
export class SettingsManager {
  static create() { return { getOrCreateDeviceId: () => "device" }; }
}
export class ModelRuntime {
  static async create() { return new ModelRuntime(); }
  getProviders() { return [{ id: "openai", name: "OpenAI", auth: { apiKey: { login: true } } }]; }
  getProviderAuthStatus() { return existsSync(auth()) ? { configured: true, source: "stored" } : { configured: false }; }
  async login(provider, authType, callbacks) {
    if (provider === "quits") {
      const line = JSON.stringify({ type: "event", event: { type: "info", message: "x".repeat(1100000) } });
      process.stdout.write(`${line}\n`, () => process.exit(0));
      return new Promise(() => {});
    }
    callbacks.notify({ type: "auth_url", url: "https://example.test/sign-in" });
    const key = await callbacks.prompt({ type: "secret", message: "API key" });
    writeFileSync(auth(), JSON.stringify({ [provider]: { type: authType, key } }));
  }
  async logout() { rmSync(auth(), { force: true }); }
}
"#;

/// Whether process `pid` is gone (or a zombie no more), within ten seconds.
fn gone(pid: &str) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < until {
        if gone_now(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// The next answer about sign-in helper `id` (`login_message` and
/// `login_closed` for it, or an `error` naming it), others skipped.
fn login_reply(connection: &Connection, id: &str) -> Value {
    loop {
        let message = plain::first_message(connection, Duration::from_secs(20))
            .unwrap_or_else(|| panic!("no answer about {id} came"));
        if message["id"] == id {
            return message;
        }
    }
}

/// The next message sign-in helper `id` wrote.
fn helper_wrote(connection: &Connection, id: &str) -> Value {
    let reply = login_reply(connection, id);
    assert_eq!(reply["type"], "login_message", "{reply}");
    reply["message"].clone()
}

/// A client of a server whose machine has gentle-pi with the stand-in Pi
/// package ([`FAKE_PI`]), past `hello`, and that machine's agent dir
/// (its credentials file, its helpers' `helper.pids`).
fn sign_in_client(scratch: &Scratch) -> (Connection, PathBuf) {
    let home = scratch.0.join("home");
    let gentle_pi = scratch.0.join("gp");
    let pi = gentle_pi.join("node_modules/@earendil-works/pi-coding-agent");
    std::fs::create_dir_all(pi.join("dist")).unwrap();
    std::fs::create_dir_all(gentle_pi.join("bin")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(gentle_pi.join("package.json"), r#"{"name":"gentle-pi"}"#).unwrap();
    std::fs::write(gentle_pi.join("bin/gentle-shell.mjs"), "").unwrap();
    std::fs::write(
        pi.join("package.json"),
        r#"{"name":"@earendil-works/pi-coding-agent","type":"module"}"#,
    )
    .unwrap();
    std::fs::write(pi.join("dist/index.js"), FAKE_PI).unwrap();

    let mut stdio = scratch.command("stdio");
    stdio
        .env("HOME", &home)
        .env("GENTLE_SHELL_BIN", gentle_pi.join("bin/gentle-shell.mjs"));
    // Where this test runs (an agent's tab) names its own homes.
    for key in [
        "PI_CODING_AGENT_DIR",
        "GENTLE_SHELL_HOME",
        "GENTLE_SHELL_ARGS",
        "GENTLE_SHELL_CONFIG",
        "GENTLE_SHELL_USER_PI_HOME",
        "GENTLE_PI_CONFIG_HOME",
    ] {
        stdio.env_remove(key);
    }
    let child = stdio
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let client = Connection::plain(Stream::Child(child), "test".into()).unwrap();
    let hello = plain::greet(&client, Duration::from_secs(20))
        .unwrap()
        .unwrap();
    assert!(plain::runs_login(&hello), "{hello}");
    (client, home.join(".gentle-shell/agent"))
}

/// A client signs in on the server's machine through the server's own
/// sign-in helper, which writes that machine's `auth.json` (under the
/// server's homes): the sign-in page, the prompt and its answer, as the
/// app's Sign in does here. Closing the helper, or the client leaving,
/// stops it; one client has at most two open, one per id.
#[test]
fn a_client_signs_in_on_the_servers_machine_through_its_helper() {
    let scratch = Scratch::new("login");
    let (client, agent) = sign_in_client(&scratch);

    client.send(&relay::login_open("s1")).unwrap();
    assert_eq!(login_reply(&client, "s1"), relay::login_opened("s1"));
    assert_eq!(helper_wrote(&client, "s1"), json!({"type": "ready"}));
    let list = relay::login_input("s1", &pi_rpc::LoginRequest::List);
    client.send(&list).unwrap();
    let providers = helper_wrote(&client, "s1");
    assert_eq!(providers["providers"][0]["id"], "openai", "{providers}");
    assert_eq!(providers["providers"][0]["configured"], false);

    let login = pi_rpc::LoginRequest::Login {
        provider: "openai".into(),
        oauth: false,
    };
    client.send(&relay::login_input("s1", &login)).unwrap();
    assert_eq!(
        helper_wrote(&client, "s1"),
        json!({"type": "event", "event": {"type": "auth_url", "url": "https://example.test/sign-in"}})
    );
    let prompt = helper_wrote(&client, "s1");
    assert_eq!(prompt["type"], "prompt", "{prompt}");
    assert_eq!(prompt["prompt"]["type"], "secret");
    let answer = pi_rpc::LoginRequest::Answer {
        id: prompt["id"].as_u64().unwrap(),
        value: "sk-on-the-server".into(),
    };
    client.send(&relay::login_input("s1", &answer)).unwrap();
    assert_eq!(
        helper_wrote(&client, "s1"),
        json!({"type": "done", "provider": "openai"})
    );
    client.send(&list).unwrap();
    let providers = helper_wrote(&client, "s1");
    assert_eq!(providers["providers"][0]["configured"], true, "{providers}");
    assert_eq!(providers["providers"][0]["source"], "stored");
    // The server's machine's auth.json: its homes, under its HOME.
    let saved = std::fs::read_to_string(agent.join("auth.json")).unwrap();
    assert!(saved.contains("sk-on-the-server"), "{saved}");

    // One per id, at most two at once.
    client.send(&relay::login_open("s1")).unwrap();
    assert_eq!(
        login_reply(&client, "s1"),
        json!({"type": "error", "id": "s1", "message": "a sign-in helper by that id is open"})
    );
    client.send(&relay::login_open("s2")).unwrap();
    assert_eq!(login_reply(&client, "s2"), relay::login_opened("s2"));
    client.send(&relay::login_open("s3")).unwrap();
    assert_eq!(
        login_reply(&client, "s3"),
        json!({"type": "error", "id": "s3",
            "message": "at most 2 sign-in helpers may be open at once"})
    );

    // Closing it stops it, and says so.
    let pids = || std::fs::read_to_string(agent.join("helper.pids")).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while pids().lines().count() < 2 {
        assert!(std::time::Instant::now() < until, "s2 never started");
        std::thread::sleep(Duration::from_millis(50));
    }
    let first = pids().lines().next().unwrap().to_string();
    client.send(&relay::login_close("s1")).unwrap();
    loop {
        let reply = login_reply(&client, "s1");
        if reply["type"] == "login_closed" {
            break;
        }
        assert_eq!(reply["type"], "login_message", "{reply}");
    }
    assert!(gone(&first), "helper {first} still runs after its close");
    client.send(&list).unwrap();
    assert_eq!(
        login_reply(&client, "s1"),
        json!({"type": "error", "id": "s1", "message": "there is no such sign-in helper"})
    );

    // The client leaving stops the one it left open.
    let second = pids().lines().nth(1).unwrap().to_string();
    assert!(!gone_now(&second), "s2 runs while its client is here");
    drop(client);
    assert!(
        gone(&second),
        "helper {second} still runs after its client left"
    );
}

/// What the server's sign-in refuses, it refuses without repeating it: an
/// answer too long or not text, a request of a type the helper doesn't
/// take. A valid answer lands in the machine's credentials. A helper that
/// ends on its own (after a line too long to relay) is closed once and
/// leaves no helper behind; a close frees its slot. Nothing it was given
/// reaches the server's log.
#[test]
fn a_servers_sign_in_refuses_without_repeating_and_closes_once() {
    let scratch = Scratch::new("login-edge");
    let (client, agent) = sign_in_client(&scratch);
    let input =
        |id: &str, request: Value| json!({"type": "login_input", "id": id, "request": request});
    let refused = |id: &str| {
        let reply = login_reply(&client, id);
        assert_eq!(reply["type"], "error", "{reply}");
        reply["message"].as_str().unwrap().to_string()
    };

    client.send(&relay::login_open("s1")).unwrap();
    assert_eq!(login_reply(&client, "s1"), relay::login_opened("s1"));
    assert_eq!(helper_wrote(&client, "s1"), json!({"type": "ready"}));

    let oversized = format!("sk-oversized-{}", "k".repeat(64 * 1024));
    let not_text = "sk-not-text-secret";
    let unknown = "sk-unknown-type-secret";
    let valid = "sk-valid-secret";
    let too_long = "an answer must be text of at most 65536 bytes";
    client
        .send(&input(
            "s1",
            json!({"type": "response", "id": 1, "value": oversized}),
        ))
        .unwrap();
    let why = refused("s1");
    assert_eq!(why, too_long);
    assert!(!why.contains("sk-oversized"), "{why}");
    client
        .send(&input(
            "s1",
            json!({"type": "response", "id": 1, "value": {"key": not_text}}),
        ))
        .unwrap();
    let why = refused("s1");
    assert_eq!(why, too_long);
    assert!(!why.contains(not_text), "{why}");
    client
        .send(&input("s1", json!({"type": "run", "code": unknown})))
        .unwrap();
    let why = refused("s1");
    assert_eq!(
        why,
        "request must be list, login, logout, response, cancel_prompt or cancel"
    );
    assert!(!why.contains(unknown), "{why}");

    let login = pi_rpc::LoginRequest::Login {
        provider: "openai".into(),
        oauth: false,
    };
    client.send(&relay::login_input("s1", &login)).unwrap();
    assert_eq!(helper_wrote(&client, "s1")["event"]["type"], "auth_url");
    let prompt = helper_wrote(&client, "s1");
    assert_eq!(prompt["type"], "prompt", "{prompt}");
    let answer = pi_rpc::LoginRequest::Answer {
        id: prompt["id"].as_u64().unwrap(),
        value: valid.into(),
    };
    client.send(&relay::login_input("s1", &answer)).unwrap();
    assert_eq!(
        helper_wrote(&client, "s1"),
        json!({"type": "done", "provider": "openai"})
    );
    let saved = std::fs::read_to_string(agent.join("auth.json")).unwrap();
    assert!(saved.contains(valid), "{saved}");

    // A close frees its slot; a second close of the same id has nothing
    // to close.
    client.send(&relay::login_open("s2")).unwrap();
    assert_eq!(login_reply(&client, "s2"), relay::login_opened("s2"));
    client.send(&relay::login_open("s3")).unwrap();
    assert_eq!(
        refused("s3"),
        "at most 2 sign-in helpers may be open at once"
    );
    client.send(&relay::login_close("s2")).unwrap();
    loop {
        let reply = login_reply(&client, "s2");
        if reply["type"] == "login_closed" {
            break;
        }
        assert_eq!(reply["type"], "login_message", "{reply}");
    }
    client.send(&relay::login_open("s3")).unwrap();
    assert_eq!(login_reply(&client, "s3"), relay::login_opened("s3"));
    client.send(&relay::login_close("s2")).unwrap();
    assert_eq!(refused("s2"), "there is no such sign-in helper");

    // s1's helper prints a line past the relay's limit and exits: the line
    // goes unrelayed and it is closed exactly once.
    let first = std::fs::read_to_string(agent.join("helper.pids"))
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    let quits = pi_rpc::LoginRequest::Login {
        provider: "quits".into(),
        oauth: false,
    };
    client.send(&relay::login_input("s1", &quits)).unwrap();
    assert_eq!(login_reply(&client, "s1"), relay::login_closed("s1"));
    // The next word about s1, after its close, is that there is none.
    client
        .send(&relay::login_input("s1", &pi_rpc::LoginRequest::List))
        .unwrap();
    assert_eq!(refused("s1"), "there is no such sign-in helper");
    assert!(gone(&first), "helper {first} still runs after it exited");

    let log = std::fs::read_to_string(scratch.0.join("state/server.log")).unwrap();
    for secret in ["sk-oversized", not_text, unknown, valid] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

/// Whether process `pid` is gone now.
fn gone_now(pid: &str) -> bool {
    !Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// `exec`, as a client sends it: `argv` in `cwd`, with `extra`'s fields
/// (`env`, `timeoutMs`) added.
fn exec(id: &str, cwd: &Path, argv: &[&str], extra: Value) -> Value {
    let mut message = json!({"type": "exec", "id": id, "cwd": cwd, "argv": argv});
    if let Value::Object(extra) = extra {
        for (field, value) in extra {
            message[field] = value;
        }
    }
    message
}

/// The next answer to an exec (`exec_result`, `exec_error` or `error`).
fn exec_answer(connection: &Connection) -> Value {
    loop {
        let message = plain::first_message(connection, Duration::from_secs(20))
            .unwrap_or_else(|| panic!("no exec answer came"));
        if matches!(
            message["type"].as_str(),
            Some("exec_result" | "exec_error" | "error")
        ) {
            return message;
        }
    }
}

#[test]
fn exec_runs_a_program_in_a_folder_and_answers_its_code_and_output() {
    let scratch = Scratch::new("exec");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    std::fs::write(project.join("readme.md"), "hi").unwrap();
    let (client, hello) = scratch.client_greeted();
    assert_eq!(hello["exec"], true, "{hello}");

    // Found on the login PATH, run in the folder, with the variables given.
    let script = "printf out; printf err >&2; printf \" %s \" \"$GREETING\"; pwd";
    client
        .send(&exec(
            "e1",
            &project,
            &["sh", "-c", script],
            json!({"env": {"GREETING": "hola"}}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_result", "id": "e1", "code": 0,
            "stdout": format!("out hola {}\n", project.display()), "stderr": "err",
            "truncated": false})
    );

    // A failing program's code; output that isn't UTF-8 comes lossy.
    client
        .send(&exec(
            "e2",
            &project,
            &["sh", "-c", "printf 'a\\377b'; exit 3"],
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_result", "id": "e2", "code": 3,
            "stdout": "a\u{FFFD}b", "stderr": "", "truncated": false})
    );

    // A folder that isn't there, or isn't a folder, and a program that
    // isn't there: why, under the id.
    let missing = Path::new("/definitely/not/here/gentle");
    client
        .send(&exec("e3", missing, &["sh"], json!({})))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_error", "id": "e3",
            "error": "/definitely/not/here/gentle: No such file or directory (os error 2)"})
    );
    let file = project.join("readme.md");
    client.send(&exec("e4", &file, &["sh"], json!({}))).unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_error", "id": "e4",
            "error": format!("{} is not a folder", file.display())})
    );
    client
        .send(&exec(
            "e5",
            &project,
            &["gentle-no-such-program"],
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_error", "id": "e5",
            "error": "program not found: gentle-no-such-program"})
    );

    // A malformed one is refused as any message is, and runs nothing.
    client
        .send(&exec(
            "e6",
            Path::new("project"),
            &["touch", "ran"],
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "error", "id": "e6",
            "message": "cwd must be an absolute folder of 1 to 4096 bytes"})
    );
    assert!(!project.join("ran").exists());
}

#[test]
fn an_exec_past_its_time_is_stopped_with_what_it_started() {
    let scratch = Scratch::new("exectime");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    let started = std::time::Instant::now();
    client
        .send(&exec(
            "t1",
            &project,
            &["sh", "-c", "sleep 30 & echo $! > child.pid; wait"],
            json!({"timeoutMs": 500}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_error", "id": "t1",
            "error": "sh took longer than 500 ms and was stopped"})
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    // The process it started went with it.
    stopped_soon(&project.join("child.pid"));
}

/// Whether process `pid` runs: there, and not a zombie (one killed and
/// not reaped yet, which `kill -0` would still find).
fn running(pid: &str) -> bool {
    let state = Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .stderr(Stdio::null())
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&state.stdout);
    let state = state.trim();
    !state.is_empty() && !state.starts_with('Z')
}

/// The process whose pid `file` holds stops running within five seconds.
fn stopped_soon(file: &Path) {
    let pid = std::fs::read_to_string(file).unwrap();
    let pid = pid.trim();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while running(pid) {
        assert!(std::time::Instant::now() < deadline, "{pid} still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The file `file` exists within ten seconds.
fn appears(file: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !file.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "no {}",
            file.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_exec_stops_with_what_it_started_when_its_client_leaves() {
    let scratch = Scratch::new("execgone");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&exec(
            "g1",
            &project,
            &[
                "sh",
                "-c",
                "sleep 30 & echo $! > child.pid; echo $$ > sh.pid; wait",
            ],
            json!({"timeoutMs": 60_000}),
        ))
        .unwrap();
    appears(&project.join("child.pid"));
    appears(&project.join("sh.pid"));
    drop(client);
    stopped_soon(&project.join("sh.pid"));
    stopped_soon(&project.join("child.pid"));
}

/// An exec whose client left is asked to stop (SIGTERM) before it is
/// killed, so one in the middle of a change (a `git commit` holding
/// `index.lock`) can clean up and exit.
#[test]
fn an_exec_whose_client_leaves_may_clean_up_before_it_stops() {
    let scratch = Scratch::new("execterm");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&exec(
            "c1",
            &project,
            &[
                "sh",
                "-c",
                "trap 'echo bye > cleaned; exit 0' TERM; echo $$ > sh.pid; \
                 while :; do sleep 0.1; done",
            ],
            json!({"timeoutMs": 60_000}),
        ))
        .unwrap();
    appears(&project.join("sh.pid"));
    drop(client);
    stopped_soon(&project.join("sh.pid"));
    assert_eq!(
        std::fs::read_to_string(project.join("cleaned")).unwrap(),
        "bye\n"
    );
}

/// One that ignores being asked is still stopped once a short grace ends.
#[test]
fn an_exec_that_ignores_being_asked_to_stop_is_killed() {
    let scratch = Scratch::new("execdeaf");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    let started = std::time::Instant::now();
    client
        .send(&exec(
            "k1",
            &project,
            &[
                "sh",
                "-c",
                "trap '' TERM; echo $$ > sh.pid; while :; do sleep 0.1; done",
            ],
            json!({"timeoutMs": 500}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_error", "id": "k1",
            "error": "sh took longer than 500 ms and was stopped"})
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    stopped_soon(&project.join("sh.pid"));
}

/// Output a process the program left running still holds open when it
/// ended isn't all of it: the answer says so.
#[test]
fn an_exec_whose_output_was_not_read_to_its_end_says_it_was_cut() {
    let scratch = Scratch::new("execdrain");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&exec(
            "d1",
            &project,
            &["sh", "-c", "echo hi; (sleep 2; echo late) &"],
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&client),
        json!({"type": "exec_result", "id": "d1", "code": 0, "stdout": "hi\n",
            "stderr": "", "truncated": true})
    );
}

#[test]
fn exec_output_past_its_limit_is_cut_and_says_so() {
    let scratch = Scratch::new("execcap");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    let script = "head -c 9000000 /dev/zero | tr '\\0' a; printf done >&2";
    client
        .send(&exec("c1", &project, &["sh", "-c", script], json!({})))
        .unwrap();
    let answer = exec_answer(&client);
    assert_eq!(answer["type"], "exec_result", "{}", answer["type"]);
    assert_eq!(answer["id"], "c1");
    assert_eq!(answer["code"], 0);
    assert_eq!(answer["stderr"], "done");
    assert_eq!(answer["truncated"], true);
    let stdout = answer["stdout"].as_str().unwrap();
    assert_eq!(stdout.len(), 8 * 1024 * 1024);
    assert!(stdout.bytes().all(|byte| byte == b'a'));
}

#[test]
fn execs_run_side_by_side_while_the_connection_keeps_answering() {
    let scratch = Scratch::new("execpar");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    // The first waits for what the second does: run one after the other,
    // the first would never end.
    client
        .send(&exec(
            "w1",
            &project,
            &[
                "sh",
                "-c",
                "while [ ! -f go ]; do sleep 0.05; done; echo one",
            ],
            json!({"timeoutMs": 15000}),
        ))
        .unwrap();
    client.send(&json!({"type": "list"})).unwrap();
    let first = plain::first_message(&client, Duration::from_secs(10)).expect("an answer");
    assert_eq!(first, json!({"type": "sessions", "sessions": []}));
    client
        .send(&exec(
            "w2",
            &project,
            &["sh", "-c", "touch go; echo two"],
            json!({}),
        ))
        .unwrap();
    let mut answers = [exec_answer(&client), exec_answer(&client)];
    answers.sort_by_key(|answer| answer["id"].as_str().unwrap_or_default().to_string());
    assert_eq!(
        answers,
        [
            json!({"type": "exec_result", "id": "w1", "code": 0, "stdout": "one\n",
                "stderr": "", "truncated": false}),
            json!({"type": "exec_result", "id": "w2", "code": 0, "stdout": "two\n",
                "stderr": "", "truncated": false}),
        ]
    );
}

/// Large exec answers to a client that pauses reading wait their turn
/// instead of overflowing the connection's queue and closing it.
#[test]
fn large_exec_answers_to_a_slow_reader_keep_the_connection() {
    use std::io::{BufRead as _, BufReader, Write as _};
    let scratch = Scratch::new("execslow");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let mut child = scratch
        .command("stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let script =
        "head -c 8500000 /dev/zero | tr '\\0' a; head -c 8500000 /dev/zero | tr '\\0' b >&2";
    writeln!(input, "{}", plain::hello()).unwrap();
    for n in 0..8 {
        let message = exec(
            &format!("f{n}"),
            &project,
            &["sh", "-c", script],
            json!({"timeoutMs": 120_000}),
        );
        writeln!(input, "{message}").unwrap();
    }
    std::thread::sleep(Duration::from_secs(5));
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut answered = 0;
    while answered < 8 {
        let line = lines.next().expect("the connection closed").unwrap();
        if line.is_empty() {
            continue;
        }
        let message: Value = serde_json::from_str(&line).expect("a whole line");
        if message["type"] == "exec_result" {
            assert_eq!(message["truncated"], true);
            answered += 1;
        }
    }
    writeln!(input, "{}", json!({"type": "list"})).unwrap();
    let still_open = lines.any(|line| line.is_ok_and(|l| l.contains("\"sessions\"")));
    assert!(still_open, "the connection closed after the answers");
    let _ = child.kill();
    let _ = child.wait();
}

/// A stand-in for this machine's Engram on loopback: each request's target
/// and `Authorization` header are recorded, and it is answered by
/// [`engram_says`]. Its port, and what it heard.
fn stand_in_engram() -> (u16, std::sync::mpsc::Receiver<(String, Option<String>)>) {
    stand_in_engram_answering(|target| {
        let (status, body) = engram_says(target);
        http_answer(status, "", body)
    })
}

/// An HTTP answer with `status`, the extra `headers` (each ending in CRLF)
/// and a JSON `body`.
fn http_answer(status: u16, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{headers}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// [`stand_in_engram`], each request answered with what `answer` makes of
/// its target (the whole HTTP answer).
fn stand_in_engram_answering(
    answer: impl Fn(&str) -> String + Send + 'static,
) -> (u16, std::sync::mpsc::Receiver<(String, Option<String>)>) {
    use std::io::{BufRead as _, BufReader, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (heard, hearing) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let Some(Ok(first)) = lines.next() else {
                continue;
            };
            let target = first.split(' ').nth(1).unwrap_or_default().to_string();
            let mut auth = None;
            for line in lines.map_while(Result::ok).take_while(|l| !l.is_empty()) {
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("authorization")
                {
                    auth = Some(value.trim().to_string());
                }
            }
            let reply = answer(&target);
            let _ = heard.send((format!("{} {target}", &first[..3]), auth));
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (port, hearing)
}

/// A loopback listener that records the first line of every connection it
/// gets and closes it: a proxy, or where a redirect points. Its port, and
/// what it heard.
fn listener_hearing() -> (u16, std::sync::mpsc::Receiver<String>) {
    use std::io::{BufRead as _, BufReader};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (heard, hearing) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let mut first = String::new();
            let _ = BufReader::new(stream).read_line(&mut first);
            let _ = heard.send(first);
        }
    });
    (port, hearing)
}

/// What the stand-in Engram answers for `target`.
fn engram_says(target: &str) -> (u16, &'static str) {
    match target {
        t if t.starts_with("/project/current") => (200, r#"{"project":"shop"}"#),
        t if t.starts_with("/observations/recent") => (200, r#"[{"id":1,"title":"one"}]"#),
        t if t.starts_with("/search") => (200, r#"[{"id":2,"title":"two"}]"#),
        "/observations/7" => (404, r#"{"error":"observation not found"}"#),
        "/projects" => (
            200,
            r#"{"count":1,"projects":[{"name":"shop","observation_count":3}]}"#,
        ),
        _ => (200, "not json"),
    }
}

/// The next answer to an Engram read (`engram_result` or `error`).
fn engram_answer(connection: &Connection) -> Value {
    loop {
        let message = plain::first_message(connection, Duration::from_secs(20))
            .unwrap_or_else(|| panic!("no engram answer came"));
        if matches!(message["type"].as_str(), Some("engram_result" | "error")) {
            return message;
        }
    }
}

/// Each of the five reads Memory makes reaches this machine's own Engram
/// as the app would ask it (`ENGRAM_URL`, `ENGRAM_HTTP_TOKEN`), answered
/// with Engram's status and JSON body; anything else is refused and never
/// reaches Engram.
#[test]
fn engram_reads_reach_this_machines_engram_and_nothing_else_does() {
    let scratch = Scratch::new("engram");
    let (port, heard) = stand_in_engram();
    let started = scratch
        .command("start")
        .env("ENGRAM_URL", format!("http://127.0.0.1:{port}/"))
        .env("ENGRAM_HTTP_TOKEN", "secret")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let (client, hello) = scratch.client_greeted();
    assert!(plain::runs_engram(&hello), "{hello}");

    let shop = json!([{"id": 1, "title": "one"}]);
    let found = json!([{"id": 2, "title": "two"}]);
    let reads = [
        (
            json!({"kind": "project", "cwd": "/home/me/my app"}),
            "/project/current?cwd=%2Fhome%2Fme%2Fmy%20app",
            json!({"status": 200, "body": {"project": "shop"}}),
        ),
        (
            json!({"kind": "recent", "project": "shop", "limit": 61}),
            "/observations/recent?project=shop&limit=61",
            json!({"status": 200, "body": shop}),
        ),
        (
            json!({"kind": "recent", "limit": 61}),
            "/observations/recent?all_projects=true&limit=61",
            json!({"status": 200, "body": shop}),
        ),
        (
            json!({"kind": "search", "q": "a&b", "project": "shop", "limit": 40}),
            "/search?q=a%26b&project=shop&limit=40",
            json!({"status": 200, "body": found}),
        ),
        (
            json!({"kind": "search", "q": "x", "limit": 40}),
            "/search?q=x&all_projects=true&limit=40",
            json!({"status": 200, "body": found}),
        ),
        (
            json!({"kind": "observation", "id": 7}),
            "/observations/7",
            json!({"status": 404, "body": {"error": "observation not found"}}),
        ),
        (
            json!({"kind": "projects"}),
            "/projects",
            json!({"status": 200, "body": {"count": 1,
                "projects": [{"name": "shop", "observation_count": 3}]}}),
        ),
        // An answer that isn't JSON comes without a body.
        (
            json!({"kind": "observation", "id": 8}),
            "/observations/8",
            json!({"status": 200}),
        ),
    ];
    for (n, (read, target, answer)) in reads.into_iter().enumerate() {
        let id = format!("m{n}");
        client
            .send(&json!({"type": "engram", "id": id, "read": read}))
            .unwrap();
        let mut expected = answer;
        expected["type"] = json!("engram_result");
        expected["id"] = json!(id);
        assert_eq!(engram_answer(&client), expected, "{read}");
        assert_eq!(
            heard.recv_timeout(Duration::from_secs(5)).unwrap(),
            (format!("GET {target}"), Some("Bearer secret".to_string()))
        );
    }

    // Not one of the five: refused, and Engram never asked.
    for read in [
        json!({"kind": "save", "title": "x"}),
        json!({"kind": "delete", "id": 7}),
        json!("/observations/7"),
        json!({"kind": "recent"}),
        json!({"kind": "recent", "limit": 0}),
        json!({"kind": "search", "q": "", "limit": 40}),
        json!({"kind": "observation", "id": -1}),
        json!({"kind": "project", "cwd": ""}),
    ] {
        client
            .send(&json!({"type": "engram", "id": "bad", "read": read}))
            .unwrap();
        let answer = engram_answer(&client);
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("error"), &json!("bad")),
            "{read}"
        );
    }
    assert!(heard.recv_timeout(Duration::from_millis(300)).is_err());
}

/// The proxy variables of the server's environment never take an Engram
/// read (and its token) anywhere but `ENGRAM_URL`.
#[test]
fn engram_reads_ignore_proxy_variables() {
    let scratch = Scratch::new("engramproxy");
    let (port, heard) = stand_in_engram();
    let (proxy, proxied) = listener_hearing();
    let mut start = scratch.command("start");
    start
        .env("ENGRAM_URL", format!("http://127.0.0.1:{port}"))
        .env("ENGRAM_HTTP_TOKEN", "secret");
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        start.env(key, format!("http://127.0.0.1:{proxy}"));
    }
    for key in ["NO_PROXY", "no_proxy"] {
        start.env_remove(key);
    }
    let started = start.output().unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client
        .send(&json!({"type": "engram", "id": "m1",
            "read": {"kind": "recent", "project": "shop", "limit": 5}}))
        .unwrap();
    assert_eq!(
        engram_answer(&client),
        json!({"type": "engram_result", "id": "m1", "status": 200,
            "body": [{"id": 1, "title": "one"}]})
    );
    assert_eq!(
        heard.recv_timeout(Duration::from_secs(5)).unwrap(),
        (
            "GET /observations/recent?project=shop&limit=5".to_string(),
            Some("Bearer secret".to_string())
        )
    );
    assert!(
        proxied.recv_timeout(Duration::from_millis(300)).is_err(),
        "the proxy was asked"
    );
}

/// Whatever a read's values hold, they stay values of its one fixed path:
/// percent-encoded, they add no parameter and change no path; fields a
/// read doesn't have are ignored; a read that isn't valid is refused and
/// never reaches Engram.
#[test]
fn engram_read_values_never_choose_the_path() {
    let scratch = Scratch::new("engrampath");
    let (port, heard) = stand_in_engram();
    let started = scratch
        .command("start")
        // Padded as an environment file may leave it: trimmed, as the app does.
        .env("ENGRAM_URL", format!(" http://127.0.0.1:{port}/ "))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    let long = "p".repeat(300);
    let reads = [
        (
            json!({"kind": "search", "q": "a&limit=1&all_projects=true#x",
                "project": "p&q=b", "limit": 40}),
            "/search?q=a%26limit%3D1%26all_projects%3Dtrue%23x&project=p%26q%3Db&limit=40"
                .to_string(),
        ),
        (
            json!({"kind": "project", "cwd": "/a?b=c/../d e+f%20"}),
            "/project/current?cwd=%2Fa%3Fb%3Dc%2F..%2Fd%20e%2Bf%2520".to_string(),
        ),
        // Fields of no read's: ignored, the path stays the read's own.
        (
            json!({"kind": "recent", "limit": 3, "path": "/observations/1",
                "method": "DELETE", "headers": {"X": "y"}}),
            "/observations/recent?all_projects=true&limit=3".to_string(),
        ),
        // An Engram project name as long as a folder's.
        (
            json!({"kind": "recent", "project": long, "limit": 3}),
            format!("/observations/recent?project={long}&limit=3"),
        ),
    ];
    for (n, (read, target)) in reads.into_iter().enumerate() {
        let id = format!("m{n}");
        client
            .send(&json!({"type": "engram", "id": id, "read": read}))
            .unwrap();
        let answer = engram_answer(&client);
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("engram_result"), &json!(id)),
            "{answer}"
        );
        assert_eq!(
            heard.recv_timeout(Duration::from_secs(5)).unwrap(),
            (format!("GET {target}"), None)
        );
    }
    for read in [
        json!({"kind": "observation", "id": "7/../../delete"}),
        json!({"kind": "observation", "id": 1.5}),
        json!({"kind": "search", "q": "a\u{0}b", "limit": 40}),
        json!({"kind": "recent", "project": "p".repeat(4097), "limit": 3}),
        json!({"kind": "recent", "project": "", "limit": 3}),
        json!({"kind": "recent", "limit": 10_001}),
        json!({"kind": "project", "cwd": "c".repeat(4097)}),
        json!({"kind": "Recent", "limit": 3}),
        json!(null),
    ] {
        client
            .send(&json!({"type": "engram", "id": "bad", "read": read}))
            .unwrap();
        let answer = engram_answer(&client);
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("error"), &json!("bad")),
            "{read}"
        );
    }
    assert!(heard.recv_timeout(Duration::from_millis(300)).is_err());
}

/// A redirect from Engram is not followed: its status goes back as
/// Engram's answer, and where it points hears nothing.
#[test]
fn an_engram_redirect_is_not_followed() {
    let scratch = Scratch::new("engram302");
    let (elsewhere, went) = listener_hearing();
    let (port, heard) = stand_in_engram_answering(move |_| {
        let location = format!("Location: http://127.0.0.1:{elsewhere}/observations/1\r\n");
        http_answer(302, &location, "{}")
    });
    let started = scratch
        .command("start")
        .env("ENGRAM_URL", format!("http://127.0.0.1:{port}"))
        .env("ENGRAM_HTTP_TOKEN", "secret")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client
        .send(&json!({"type": "engram", "id": "m1",
            "read": {"kind": "observation", "id": 7}}))
        .unwrap();
    assert_eq!(
        engram_answer(&client),
        json!({"type": "engram_result", "id": "m1", "status": 302, "body": {}})
    );
    assert!(heard.recv_timeout(Duration::from_secs(5)).is_ok());
    assert!(
        went.recv_timeout(Duration::from_millis(300)).is_err(),
        "the redirect was followed"
    );
}

/// An answer from Engram larger than one exec stream's
/// (`relay::EXEC_OUTPUT_LIMIT`, 8 MiB) isn't sent on: the read says so.
#[test]
fn an_engram_answer_past_its_cap_is_refused_naming_it() {
    let scratch = Scratch::new("engrambig");
    let (port, _heard) = stand_in_engram_answering(|_| {
        let body = format!("\"{}\"", "a".repeat(relay::EXEC_OUTPUT_LIMIT + 1));
        http_answer(200, "", &body)
    });
    let started = scratch
        .command("start")
        .env("ENGRAM_URL", format!("http://127.0.0.1:{port}"))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client
        .send(&json!({"type": "engram", "id": "m1",
            "read": {"kind": "recent", "limit": 5}}))
        .unwrap();
    assert_eq!(
        engram_answer(&client),
        json!({"type": "error", "id": "m1",
            "message": "Engram's answer is larger than 8 MiB"})
    );
}

/// Why an Engram read got no answer says what went wrong (Engram not
/// answering in time, an `ENGRAM_URL` that isn't an address, a secure
/// connection that failed), and the server's log keeps the cause.
#[test]
fn an_engram_read_says_why_engram_could_not_be_asked() {
    // Takes connections and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_port = silent.local_addr().unwrap().port();
    // Plain HTTP where TLS is expected: it answers before it is asked.
    let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let plain_port = plain.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        for stream in plain.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.write_all(http_answer(400, "", "{}").as_bytes());
            let _ = stream.read(&mut [0; 1024]);
        }
    });
    for (name, url, said) in [
        (
            "engramslow",
            format!("http://127.0.0.1:{silent_port}"),
            "Engram didn't answer in 8 s",
        ),
        (
            "engramurl",
            "http://not a host".to_string(),
            "ENGRAM_URL on this machine is not an address Engram can be reached at",
        ),
        (
            "engramtls",
            format!("https://127.0.0.1:{plain_port}"),
            "could not make a secure (TLS) connection to Engram on this machine",
        ),
    ] {
        let scratch = Scratch::new(name);
        let started = scratch
            .command("start")
            .env("ENGRAM_URL", url)
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
        let client = scratch.client();
        client
            .send(&json!({"type": "engram", "id": "m1",
                "read": {"kind": "recent", "limit": 5}}))
            .unwrap();
        let answer = engram_answer(&client);
        let log = std::fs::read_to_string(scratch.0.join("state/server.log")).unwrap();
        assert_eq!(
            answer,
            json!({"type": "error", "id": "m1", "message": said}),
            "{name}: {log}"
        );
        assert!(log.contains("engram read failed: "), "{name}: {log}");
    }
    drop(silent);
}

/// A read while this machine's Engram isn't running says so.
#[test]
fn an_engram_read_says_when_engram_is_not_running_here() {
    let scratch = Scratch::new("engramoff");
    let started = scratch
        .command("start")
        .env("ENGRAM_URL", format!("http://127.0.0.1:{}", free_port()))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    let read = json!({"type": "engram", "id": "m1",
        "read": {"kind": "recent", "limit": 5}});
    client.send(&read).unwrap();
    assert_eq!(
        engram_answer(&client),
        json!({"type": "error", "id": "m1",
            "message": "Engram is not running on this machine"})
    );
}

/// The next answer to a file read (`fs_list_result`, `fs_read_result` or
/// `error`).
fn fs_answer(connection: &Connection) -> Value {
    loop {
        let message = plain::first_message(connection, Duration::from_secs(20))
            .unwrap_or_else(|| panic!("no file answer came"));
        if matches!(
            message["type"].as_str(),
            Some("fs_list_result" | "fs_read_result" | "error")
        ) {
            return message;
        }
    }
}

/// A remote tab's Files reads this machine's folders as the app's tree
/// reads its own: one level, folders first, `.gitignore` (here and in
/// parent folders) honored unless ignored entries are asked for, which come
/// marked, and `.git` never; the same listing the app makes
/// (`relay::listing::list_dir`).
#[test]
fn a_folder_lists_as_the_apps_tree_lists_it() {
    let scratch = Scratch::new("fslist");
    let (client, hello) = scratch.client_greeted();
    assert!(plain::runs_files(&hello), "{hello}");
    let root = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    std::fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
    for dir in [".git", "target/debug", "src/nested"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in ["main.rs", "debug.log", "src/lib.rs", "src/trace.log"] {
        std::fs::write(root.join(file), "x").unwrap();
    }
    let list = |dir: &Path, show: bool| {
        let id = format!("l{show}");
        client
            .send(&relay::fs_list(&id, dir.to_str().unwrap(), show))
            .unwrap();
        let answer = fs_answer(&client);
        assert_eq!(answer["id"], id.as_str(), "{answer}");
        let listed = relay::parse_fs_list_answer(&answer).unwrap().unwrap();
        assert!(!listed.truncated);
        let entries = listed.entries;
        // The app's own listing of the same folder, entry for entry.
        let apps: Vec<relay::FsEntry> = relay::listing::list_dir(dir, show)
            .into_iter()
            .map(|e| relay::FsEntry {
                name: e.name,
                is_dir: e.is_dir,
                hidden: e.hidden,
                ignored: e.ignored,
            })
            .collect();
        assert_eq!(entries, apps);
        entries
            .into_iter()
            .map(|e| (e.name, e.is_dir, e.ignored))
            .collect::<Vec<_>>()
    };
    let shown = list(&root, false);
    for (name, is_dir, _) in [("src", true, false), ("main.rs", false, false)] {
        assert!(shown.contains(&(name.into(), is_dir, false)), "{shown:?}");
    }
    assert_eq!(shown.first(), Some(&("src".to_string(), true, false)));
    for gone in ["target", "debug.log", ".git"] {
        assert!(!shown.iter().any(|(name, ..)| name == gone), "{gone}");
    }
    let all = list(&root, true);
    assert!(all.contains(&("target".into(), true, true)), "{all:?}");
    assert!(all.contains(&("debug.log".into(), false, true)), "{all:?}");
    assert!(!all.iter().any(|(name, ..)| name == ".git"));
    // The root's `.gitignore` still applies listing a subfolder.
    assert_eq!(
        list(&root.join("src"), false),
        vec![
            ("nested".to_string(), true, false),
            ("lib.rs".to_string(), false, false)
        ]
    );
}

/// A file reads whole up to the limit asked, its first bytes past it (said
/// cut), or only its size and when it was written with `0`; a folder, a
/// relative or missing path, and a limit past `FS_READ_LIMIT` are refused,
/// and so is listing a file.
#[test]
fn a_file_reads_up_to_its_limit_and_nothing_else_does() {
    let scratch = Scratch::new("fsread");
    let client = scratch.client();
    let root = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let file = root.join("main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let modified = std::fs::metadata(&file)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let path = file.to_str().unwrap();
    let read = |limit: u64| {
        client.send(&relay::fs_read("r", path, limit)).unwrap();
        relay::parse_fs_read_answer(&fs_answer(&client))
            .unwrap()
            .unwrap()
    };
    let whole = read(relay::FS_READ_LIMIT);
    assert_eq!(
        whole,
        relay::FsFile {
            len: 13,
            modified: Some(modified),
            data: b"fn main() {}\n".to_vec(),
            truncated: false
        }
    );
    let cut = read(3);
    assert_eq!(
        (cut.len, cut.data, cut.truncated),
        (13, b"fn ".to_vec(), true)
    );
    let stamp = read(0);
    assert_eq!(
        (stamp.len, stamp.modified, stamp.data.len()),
        (13, Some(modified), 0)
    );

    let missing = root.join("missing.rs");
    for (n, wrong) in [
        relay::fs_read("w0", root.to_str().unwrap(), 10),
        relay::fs_read("w1", missing.to_str().unwrap(), 10),
        relay::fs_read("w2", "main.rs", 10),
        relay::fs_read("w3", path, relay::FS_READ_LIMIT + 1),
        relay::fs_list("w4", path, false),
        relay::fs_list("w5", missing.to_str().unwrap(), false),
    ]
    .into_iter()
    .enumerate()
    {
        client.send(&wrong).unwrap();
        let answer = fs_answer(&client);
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("error"), &json!(format!("w{n}"))),
            "{wrong}: {answer}"
        );
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn main() {}\n");
}

/// A path that isn't a regular file (a FIFO, a character device) is
/// refused before it is opened, so a read never waits on it: the answer
/// comes at once, `error`, and the next read is answered too.
#[test]
fn what_isnt_a_regular_file_is_refused_without_waiting_on_it() {
    let scratch = Scratch::new("fsfifo");
    let client = scratch.client();
    let root = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let fifo = root.join("pipe");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let file = root.join("main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    for (n, path) in [fifo.as_path(), Path::new("/dev/null")]
        .into_iter()
        .enumerate()
    {
        let id = format!("x{n}");
        client
            .send(&relay::fs_read(&id, path.to_str().unwrap(), 10))
            .unwrap();
        let answer = fs_answer(&client);
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("error"), &json!(id)),
            "{path:?}: {answer}"
        );
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|m| m.contains("not a regular file")),
            "{answer}"
        );
    }
    client
        .send(&relay::fs_read("ok", file.to_str().unwrap(), 10))
        .unwrap();
    let answer = fs_answer(&client);
    assert_eq!(answer["type"], "fs_read_result", "{answer}");
}

/// A folder that is there but can't be read answers why (permission
/// denied), never an empty listing that looks like an empty folder.
#[test]
fn an_unreadable_folder_says_why_instead_of_listing_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new("fslocked");
    let client = scratch.client();
    let root = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let locked = root.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("secret.txt"), "x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Whoever reads every folder anyway (root) has nothing to refuse.
    let readable = std::fs::read_dir(&locked).is_ok();
    let answer = (!readable).then(|| {
        client
            .send(&relay::fs_list("l", locked.to_str().unwrap(), false))
            .unwrap();
        fs_answer(&client)
    });
    // Readable again, so the scratch folder goes whatever the answer was.
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if let Some(answer) = answer {
        assert_eq!(
            (&answer["type"], &answer["id"]),
            (&json!("error"), &json!("l")),
            "{answer}"
        );
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|m| m.contains(locked.to_str().unwrap())),
            "{answer}"
        );
    }
}

/// A folder of more entries than `FOLDER_LIMIT` lists its first ones and
/// says it was cut; one within it says it wasn't.
#[test]
fn a_folder_past_the_limit_says_it_was_cut() {
    let scratch = Scratch::new("fsmany");
    let client = scratch.client();
    let root = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let many = root.join("many");
    std::fs::create_dir_all(&many).unwrap();
    for n in 0..=relay::FOLDER_LIMIT {
        std::fs::write(many.join(format!("f{n:05}")), "").unwrap();
    }
    for (id, dir, count, cut) in [
        ("many", &many, relay::FOLDER_LIMIT, true),
        ("root", &root, 1, false),
    ] {
        client
            .send(&relay::fs_list(id, dir.to_str().unwrap(), false))
            .unwrap();
        let answer = fs_answer(&client);
        assert_eq!(answer["id"], id, "{answer}");
        assert_eq!(answer["entries"].as_array().map(Vec::len), Some(count));
        assert_eq!(answer["truncated"], cut, "{id}");
    }
}

/// The largest read (`FS_READ_LIMIT`, 8 MiB) comes through whole, in one
/// answer, within the time a client waits for one.
#[test]
fn the_largest_read_arrives_whole_in_time() {
    use std::sync::Arc;
    let scratch = Scratch::new("fsbig");
    let client = Arc::new(scratch.client());
    let root = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let file = root.join("big.bin");
    let bytes: Vec<u8> = (0..relay::FS_READ_LIMIT as usize)
        .map(|n| (n % 251) as u8)
        .collect();
    std::fs::write(&file, &bytes).unwrap();
    let execs = Arc::new(pi_rpc::remote::Execs::default());
    let (incoming, reading) = (client.incoming(), execs.clone());
    let reader = std::thread::spawn(move || {
        while let Ok(message) = incoming.recv_blocking() {
            reading.deliver(&message);
        }
        reading.lost();
    });
    let started = std::time::Instant::now();
    let read = execs
        .read_file(&client, file.to_str().unwrap(), relay::FS_READ_LIMIT)
        .expect("read within the answer margin");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_eq!((read.len, read.truncated), (relay::FS_READ_LIMIT, false));
    assert!(read.data == bytes, "the bytes came back as they are");
    drop(execs);
    drop(client);
    drop(reader);
}

#[test]
fn stop_ends_the_server_and_its_sessions() {
    let scratch = Scratch::new("stop");
    let project = scratch.project().join("project");
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"].clone();
    client
        .send(&relay::attach(session.as_str().unwrap()))
        .unwrap();
    next(&client, "snapshot");

    let stopped = scratch.command("stop").output().unwrap();
    assert!(stopped.status.success());
    assert_eq!(String::from_utf8_lossy(&stopped.stdout).trim(), "stopped");
    let detached = next(&client, "detached");
    assert_eq!(detached["reason"], "the server stopped");
    let status = scratch.command("status").output().unwrap();
    assert!(String::from_utf8_lossy(&status.stdout).starts_with("not running"));
}

/// `pi_rpc::remote::ssh::connect` as the app runs it, with a stand-in
/// `ssh` found first on the search PATH: it logs its arguments and runs the
/// remote command in `sh`, as sshd would in the login shell, on the PATH
/// given. The command must find the server there, or say it isn't
/// installed; a refused login must say so.
#[test]
fn the_app_reaches_the_server_through_ssh_and_says_why_when_it_cant() {
    let scratch = Scratch::new("ssh");
    let bin = scratch.0.join("bin");
    let empty = scratch.0.join("empty");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&empty).unwrap();
    std::os::unix::fs::symlink(SERVER, bin.join("gentle-shell-server")).unwrap();
    let fake_ssh = |body: &str| {
        let ssh = empty.join("ssh");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{log}'\n{body}\n",
            log = scratch.0.join("ssh.log").display()
        );
        std::fs::write(&ssh, script).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    pi_rpc::set_extra_path(vec![empty.clone()]);
    let remote = |path: &Path| {
        format!(
            "for last; do :; done\n\
             export HOME='{home}' PATH='{path}':/usr/bin:/bin \
             GENTLE_SHELL_SERVER_DIR='{state}' GENTLE_SHELL_BIN='{agent}'\n\
             exec sh -c \"$last\"",
            home = scratch.0.display(),
            path = path.display(),
            state = scratch.0.join("state").display(),
            agent = scratch.0.join("gentle-shell").display(),
        )
    };

    fake_ssh(&remote(&bin));
    let (connection, hello) = pi_rpc::remote::ssh::connect("me@box", Some(2222)).unwrap();
    assert!(plain::closes_with_undo(&hello), "{hello}");
    assert_eq!(connection.peer_key(), "ssh://me@box");
    connection.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&connection, "sessions")["sessions"], json!([]));
    let args = std::fs::read_to_string(scratch.0.join("ssh.log")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&"BatchMode=yes"));
    let dashes = args.iter().position(|arg| *arg == "--").unwrap();
    assert_eq!(&args[dashes - 2..dashes], ["-p", "2222"]);
    assert_eq!(args[dashes + 1], "me@box");
    drop(connection);

    fake_ssh(&remote(&empty));
    let missing = pi_rpc::remote::ssh::connect("box", None).err().unwrap();
    assert!(
        missing.to_string().contains("is not installed on box"),
        "{missing:#}"
    );

    fake_ssh("echo 'me@box: Permission denied (publickey).' >&2; exit 255");
    let denied = pi_rpc::remote::ssh::connect("me@box", None).err().unwrap();
    assert!(
        denied.to_string().contains("without a prompt"),
        "{denied:#}"
    );
}

/// A stand-in `tailscale` CLI in `scratch` that puts this machine's
/// tailnet address on loopback, answering `status` with `status.json` and
/// `whois` with `whois.json` ([`tailnet_status`], [`tailnet_caller`]).
fn stand_in_tailscale(scratch: &Scratch) -> PathBuf {
    let tailscale = scratch.0.join("tailscale");
    std::fs::write(
        &tailscale,
        format!(
            "#!/bin/sh\ncase \"$1\" in status) cat '{dir}/status.json' ;; whois) cat '{dir}/whois.json' ;; esac\n",
            dir = scratch.0.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&tailscale, std::fs::Permissions::from_mode(0o755)).unwrap();
    tailscale
}

/// This machine, as the stand-in `tailscale status` says: owned by user 7
/// unless `tags`, at 127.0.0.1, named box.tail1234.ts.net.
fn tailnet_status(scratch: &Scratch, tags: Value) {
    let status = json!({
        "BackendState": "Running",
        "Self": {"UserID": 7, "Tags": tags, "TailscaleIPs": ["127.0.0.1"],
            "DNSName": "box.tail1234.ts.net."},
        "User": {"7": {"ID": 7, "LoginName": "me@example.com"}}
    });
    std::fs::write(scratch.0.join("status.json"), status.to_string()).unwrap();
}

/// Who calls, as the stand-in `tailscale whois` says: `user` on laptop.
fn tailnet_caller(scratch: &Scratch, user: i64) {
    let whois = json!({
        "Node": {"ComputedName": "laptop"},
        "UserProfile": {"ID": user, "LoginName": format!("user{user}@example.com")}
    });
    std::fs::write(scratch.0.join("whois.json"), whois.to_string()).unwrap();
}

/// Dial the tailnet listener on loopback `port` and say `hello`.
fn dial_tailnet(port: u16) -> std::io::Result<(Connection, anyhow::Result<Option<Value>>)> {
    let socket = std::net::TcpStream::connect(("127.0.0.1", port))?;
    let connection = Connection::plain(Stream::Tcp(socket), "test".into()).unwrap();
    let greeted = plain::greet(&connection, Duration::from_secs(10));
    Ok((connection, greeted))
}

/// The tailnet listener with a stand-in `tailscale` CLI that puts this
/// machine's tailnet address on loopback and names each caller from
/// `whois.json`: the owner gets in, another user is refused with why, and
/// a tagged machine won't listen unless told whom to let in.
#[test]
fn the_tailnet_listener_lets_in_the_machine_owner_only() {
    let scratch = Scratch::new("tailnet");
    let tailscale = stand_in_tailscale(&scratch);
    let status = |tags: Value| tailnet_status(&scratch, tags);
    let whois = |user: i64| tailnet_caller(&scratch, user);
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let start = |extra: &[&str]| {
        scratch
            .command("start")
            .arg(format!("--tailnet={port}"))
            .args(extra)
            .env("GENTLE_SHELL_TAILSCALE", &tailscale)
            .output()
            .unwrap()
    };
    let dial = || dial_tailnet(port).unwrap();

    status(json!(["tag:server"]));
    let refused = start(&[]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("stopped at once"));
    let log = std::fs::read_to_string(scratch.0.join("state/server.log")).unwrap();
    assert!(log.contains("tagged in Tailscale"), "{log}");

    status(json!(null));
    assert!(start(&[]).status.success());
    // This machine's clients are told where the tailnet reaches it: the
    // address alone, for a QR code another device of the owner scans.
    let local = scratch.client();
    local.send(&relay::host(None)).unwrap();
    assert_eq!(
        relay::parse_hosting(&next(&local, "hosting"))
            .unwrap()
            .tailnet
            .and_then(|tailnet| tailnet.address),
        Some(format!("tailscale://box.tail1234.ts.net:{port}"))
    );
    whois(7);
    let (owner, greeted) = dial();
    assert!(greeted.unwrap().is_some());
    owner.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&owner, "sessions")["sessions"], json!([]));
    // How an agent starts is for this machine's own programs to choose.
    let launch = relay::Launch {
        env: vec![("GENTLE_UI_MODE".into(), "full".into())],
        ..relay::Launch::default()
    };
    owner
        .send(&relay::open_with(
            "o1",
            scratch.project().to_str().unwrap(),
            &launch,
            None,
        ))
        .unwrap();
    assert_eq!(
        next(&owner, "error")["message"],
        "only a client on this machine may choose how an agent starts"
    );

    whois(8);
    let (_, greeted) = dial();
    assert_eq!(
        greeted.unwrap_err().to_string(),
        "the server refused: user8@example.com is not this machine's owner in Tailscale"
    );
}

/// The next `hosting`, read.
fn hosting_of(connection: &Connection) -> relay::Hosting {
    relay::parse_hosting(&next(connection, "hosting")).unwrap()
}

/// Reachable from the tailnet, switched from this machine: on and off at
/// once, by the same owner-only policy as `--tailnet`, and kept across a
/// restart, on the port it listened on.
#[test]
fn the_tailnet_switch_listens_and_stops_at_once_and_is_kept_across_a_restart() {
    let scratch = Scratch::new("tswitch");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    tailnet_caller(&scratch, 7);
    let port = free_port();
    let start = |extra: &[String]| {
        let started = scratch
            .command("start")
            .args(extra)
            .env("GENTLE_SHELL_TAILSCALE", &tailscale)
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
    };
    let address = format!("tailscale://box.tail1234.ts.net:{port}");
    // Listening there, reached at that address.
    let listening = Some(relay::TailnetStatus {
        address: Some(address.clone()),
        error: None,
    });

    // Started with --tailnet: the switch says on.
    start(&[format!("--tailnet={port}")]);
    let local = scratch.client();
    local.send(&relay::tailnet(None)).unwrap();
    assert_eq!(hosting_of(&local).tailnet, listening);
    let (owner, greeted) = dial_tailnet(port).unwrap();
    assert!(greeted.unwrap().is_some());

    // Only this machine's own programs switch it.
    owner.send(&relay::tailnet(Some(false))).unwrap();
    assert!(
        next(&owner, "error")["message"]
            .as_str()
            .unwrap()
            .contains("only a client on this machine"),
    );

    // Off: nothing listens, and who came in that way is let go, promptly.
    let asked = std::time::Instant::now();
    local.send(&relay::tailnet(Some(false))).unwrap();
    assert_eq!(hosting_of(&local).tailnet, None);
    assert!(asked.elapsed() < Duration::from_secs(1));
    assert!(
        dial_tailnet(port).is_err(),
        "the tailnet port still answers"
    );
    let gone = owner.incoming();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while gone.recv_blocking().is_ok() {
        assert!(
            std::time::Instant::now() < deadline,
            "the tailnet client stayed"
        );
    }

    // On again, at once.
    local.send(&relay::tailnet(Some(true))).unwrap();
    assert_eq!(hosting_of(&local).tailnet, listening);
    assert!(dial_tailnet(port).unwrap().1.unwrap().is_some());

    // A restart without --tailnet listens again, on the same port.
    assert!(scratch.command("stop").output().unwrap().status.success());
    drop(local);
    start(&[]);
    let local = scratch.client();
    local.send(&relay::tailnet(None)).unwrap();
    assert_eq!(hosting_of(&local).tailnet, listening);
    assert!(dial_tailnet(port).unwrap().1.unwrap().is_some());

    // Switched off, a restart stays off.
    local.send(&relay::tailnet(Some(false))).unwrap();
    hosting_of(&local);
    assert!(scratch.command("stop").output().unwrap().status.success());
    drop(local);
    start(&[]);
    let local = scratch.client();
    local.send(&relay::tailnet(None)).unwrap();
    assert_eq!(hosting_of(&local).tailnet, None);
    assert!(dial_tailnet(port).is_err());

    // A tagged machine refuses, saying why, as --tailnet does.
    tailnet_status(&scratch, json!(["tag:server"]));
    local.send(&relay::tailnet(Some(true))).unwrap();
    let tagged = hosting_of(&local).tailnet.expect("switched on");
    assert_eq!(tagged.address, None);
    let why = tagged.error.unwrap_or_default();
    assert!(why.contains("tagged in Tailscale"), "{why}");
    assert!(dial_tailnet(port).is_err());
}

/// `--tailnet=PORT` keeps its port: switched on later from this machine,
/// after a restart without it, the server listens there again.
#[test]
fn the_tailnet_port_given_at_start_is_the_one_switched_on_later() {
    let scratch = Scratch::new("tport");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    tailnet_caller(&scratch, 7);
    let port = free_port();
    let start = |extra: &[String]| {
        let started = scratch
            .command("start")
            .args(extra)
            .env("GENTLE_SHELL_TAILSCALE", &tailscale)
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
    };
    start(&[format!("--tailnet={port}")]);
    assert!(scratch.command("stop").output().unwrap().status.success());

    start(&[]);
    let local = scratch.client();
    local.send(&relay::tailnet(None)).unwrap();
    assert_eq!(hosting_of(&local).tailnet, None);
    local.send(&relay::tailnet(Some(true))).unwrap();
    let address = hosting_of(&local)
        .tailnet
        .and_then(|tailnet| tailnet.address);
    assert_eq!(
        address,
        Some(format!("tailscale://box.tail1234.ts.net:{port}"))
    );
    assert!(dial_tailnet(port).unwrap().1.unwrap().is_some());
}

/// Switched on, but Tailscale isn't running yet when the server starts:
/// it says why, keeps trying in the background, and listens once
/// Tailscale runs, telling this machine's clients.
#[test]
fn a_switched_on_tailnet_listens_once_tailscale_runs_after_the_server_started() {
    let scratch = Scratch::new("tretry");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    tailnet_caller(&scratch, 7);
    let port = free_port();
    let start = |extra: &[String]| {
        let started = scratch
            .command("start")
            .args(extra)
            .env("GENTLE_SHELL_TAILSCALE", &tailscale)
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
    };
    // Switched on, on this port.
    start(&[format!("--tailnet={port}")]);
    let local = scratch.client();
    local.send(&relay::tailnet(Some(true))).unwrap();
    hosting_of(&local);
    assert!(scratch.command("stop").output().unwrap().status.success());
    drop(local);

    // Tailscale isn't up yet when the server starts.
    let stopped = json!({"BackendState": "Stopped", "Self": {}});
    std::fs::write(scratch.0.join("status.json"), stopped.to_string()).unwrap();
    start(&[]);
    let local = scratch.client();
    local.send(&relay::tailnet(None)).unwrap();
    let waiting = hosting_of(&local).tailnet.expect("switched on");
    assert_eq!(waiting.address, None);
    let why = waiting.error.unwrap_or_default();
    assert!(why.contains("tailscale up"), "{why}");
    assert!(dial_tailnet(port).is_err());

    // Tailscale comes up: the server listens without being asked again.
    tailnet_status(&scratch, json!(null));
    let address = format!("tailscale://box.tail1234.ts.net:{port}");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let tailnet = hosting_of(&local).tailnet.expect("switched on");
        if tailnet.address.as_deref() == Some(address.as_str()) {
            assert_eq!(tailnet.error, None);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "never listened");
    }
    assert!(dial_tailnet(port).unwrap().1.unwrap().is_some());
}

/// The machine list is written only by this machine's own programs or by
/// its owner over the tailnet: someone let in only by
/// `--tailnet-allow-identified` reads it but can't change it.
#[test]
fn only_the_owner_writes_the_machine_list_from_the_tailnet() {
    let scratch = Scratch::new("towner");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--tailnet={port}"))
        .arg("--tailnet-allow-identified")
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let local = scratch.client();
    let studio = machine("studio", "ssh://me@studio");
    local
        .send(&relay::make_host(std::slice::from_ref(&studio)))
        .unwrap();
    assert!(machines_of(&local).host);

    tailnet_caller(&scratch, 8);
    let (stranger, greeted) = dial_tailnet(port).unwrap();
    assert!(greeted.unwrap().is_some());
    stranger.send(&relay::machines()).unwrap();
    assert_eq!(
        machines_of(&stranger).machines,
        std::slice::from_ref(&studio)
    );
    for (message, what) in [
        (relay::make_host(&[]), "make this machine the host"),
        (relay::put_machines(&[]), "change the machine list"),
        (
            relay::step_down("ssh://me@vps"),
            "change which machine is the host",
        ),
        (relay::notify(), "change its notifications"),
        (relay::set_ntfy(None), "change its notifications"),
        (
            relay::notify_test(relay::NotifyChannel::Ntfy),
            "change its notifications",
        ),
    ] {
        stranger.send(&message).unwrap();
        assert_eq!(
            next(&stranger, "error")["message"],
            format!("only this machine's owner may {what}")
        );
    }
    local.send(&relay::machines()).unwrap();
    assert_eq!(machines_of(&local).machines, [studio]);

    // Its owner may.
    tailnet_caller(&scratch, 7);
    let (owner, greeted) = dial_tailnet(port).unwrap();
    assert!(greeted.unwrap().is_some());
    owner.send(&relay::put_machines(&[])).unwrap();
    assert!(machines_of(&owner).machines.is_empty());
    owner.send(&relay::notify()).unwrap();
    assert!(relay::parse_notify_status(&next(&owner, "notify")).is_some());
}

/// `exec` runs for the machine's owner over the tailnet, and someone let in
/// only by `--tailnet-allow-identified` is refused and runs nothing.
#[test]
fn exec_is_for_this_machines_owner_only_over_the_tailnet() {
    let scratch = Scratch::new("texec");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--tailnet={port}"))
        .arg("--tailnet-allow-identified")
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");

    tailnet_caller(&scratch, 8);
    let (stranger, greeted) = dial_tailnet(port).unwrap();
    assert!(greeted.unwrap().is_some());
    stranger
        .send(&exec("r1", &project, &["touch", "ran"], json!({})))
        .unwrap();
    assert_eq!(
        exec_answer(&stranger),
        json!({"type": "exec_error", "id": "r1",
            "error": "only this machine's owner may run commands on it"})
    );
    assert!(!project.join("ran").exists());
    // A terminal is a program run here: refused the same way.
    stranger
        .send(&json!({"type": "terminal_open", "id": "t1", "cwd": project, "rows": 24, "cols": 80}))
        .unwrap();
    assert_eq!(
        next(&stranger, "error"),
        json!({"type": "error", "id": "t1",
            "message": "only this machine's owner may run commands on it"})
    );
    stranger
        .send(&json!({"type": "terminal_list", "id": "t2"}))
        .unwrap();
    assert_eq!(
        next(&stranger, "error")["message"],
        "only this machine's owner may run commands on it"
    );

    tailnet_caller(&scratch, 7);
    let (owner, greeted) = dial_tailnet(port).unwrap();
    let greeted = greeted.unwrap().unwrap();
    assert_eq!(greeted["exec"], true);
    assert!(plain::supports_terminal_sessions(&greeted));
    owner
        .send(&exec("r2", &project, &["sh", "-c", "echo mine"], json!({})))
        .unwrap();
    assert_eq!(
        exec_answer(&owner),
        json!({"type": "exec_result", "id": "r2", "code": 0, "stdout": "mine\n",
            "stderr": "", "truncated": false})
    );
    // Nothing the stranger asked for opened.
    owner
        .send(&json!({"type": "terminal_list", "id": "t3"}))
        .unwrap();
    assert_eq!(
        next(&owner, "terminals"),
        json!({"type": "terminals", "id": "t3", "terminals": []})
    );
}

/// ntfy is kept owner-only, its token never comes back, and a test that
/// doesn't go says why.
#[test]
fn ntfy_is_set_kept_owner_only_and_a_test_says_why_it_did_not_go() {
    let scratch = Scratch::new("ntfy");
    let local = scratch.client();
    local.send(&relay::notify()).unwrap();
    assert_eq!(
        relay::parse_notify_status(&next(&local, "notify")),
        Some(relay::NotifyStatus::default())
    );

    // Nothing listens there: the test fails, and says so.
    let url = format!("https://127.0.0.1:{}/gentle-x1", free_port());
    let ntfy = relay::NtfySetting {
        url: url.clone(),
        token: Some(Some("tk_secret".into())),
    };
    local.send(&relay::set_ntfy(Some(&ntfy))).unwrap();
    let told = next(&local, "notify");
    assert!(!told.to_string().contains("tk_secret"), "{told}");
    assert_eq!(
        relay::parse_notify_status(&told),
        Some(relay::NotifyStatus {
            ntfy: Some(relay::NtfyStatus {
                url,
                token_set: true
            }),
            push_phones: 0,
        })
    );
    let kept = scratch.0.join("state/notify.json");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    local
        .send(&relay::notify_test(relay::NotifyChannel::Ntfy))
        .unwrap();
    let (channel, outcome) = relay::parse_notify_tested(&next(&local, "notify_tested")).unwrap();
    assert_eq!(channel, relay::NotifyChannel::Ntfy);
    let why = outcome.unwrap_err();
    assert!(why.starts_with("could not reach ntfy"), "{why}");

    // No phone subscribed: a Web Push test says so.
    local
        .send(&relay::notify_test(relay::NotifyChannel::Push))
        .unwrap();
    let (_, outcome) = relay::parse_notify_tested(&next(&local, "notify_tested")).unwrap();
    assert!(outcome.unwrap_err().starts_with("no phone is subscribed"));

    // Off.
    local.send(&relay::set_ntfy(None)).unwrap();
    assert_eq!(
        relay::parse_notify_status(&next(&local, "notify")),
        Some(relay::NotifyStatus::default())
    );
}

fn machine(name: &str, fingerprint: &str) -> Value {
    json!({"name": name, "host": name, "port": 22, "fingerprint": fingerprint})
}

/// The next `machines`, read.
fn machines_of(connection: &Connection) -> relay::MachineList {
    relay::parse_machine_list(&next(connection, "machines")).unwrap()
}

/// Make host: the server keeps the machine list, owner only, across a
/// restart, and every client hears it; once another machine is the host it
/// says where the host moved.
#[test]
fn the_host_keeps_the_machine_list_and_says_where_the_host_moved() {
    let scratch = Scratch::new("hostrole");
    let (first, hello) = scratch.client_greeted();
    assert_eq!(plain::server_os(&hello), Some(std::env::consts::OS));
    assert!(!plain::is_host(&hello));
    first.send(&relay::machines()).unwrap();
    assert_eq!(machines_of(&first), relay::MachineList::default());
    let studio = machine("studio", "ssh://me@studio");
    first
        .send(&relay::put_machines(std::slice::from_ref(&studio)))
        .unwrap();
    assert_eq!(
        next(&first, "error")["message"],
        "this machine isn't the host"
    );

    // Made host: it keeps the list, and every client hears it.
    let other = scratch.client();
    first
        .send(&relay::make_host(std::slice::from_ref(&studio)))
        .unwrap();
    let host = relay::MachineList {
        host: true,
        moved: None,
        machines: vec![studio.clone()],
    };
    assert_eq!(machines_of(&first), host);
    assert_eq!(machines_of(&other), host);
    let file = scratch.0.join("state/machines.json");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // Read and replaced on the host.
    let vps = machine("vps", "tailscale://vps:47471");
    first
        .send(&relay::put_machines(&[studio.clone(), vps.clone()]))
        .unwrap();
    assert_eq!(machines_of(&other).machines, [studio.clone(), vps.clone()]);
    other.send(&relay::machines()).unwrap();
    assert_eq!(machines_of(&other).machines, [studio.clone(), vps.clone()]);

    // Kept across a restart, and said in hello.
    assert!(scratch.command("stop").output().unwrap().status.success());
    drop((first, other));
    let (client, hello) = scratch.client_greeted();
    assert!(plain::is_host(&hello));
    client.send(&relay::machines()).unwrap();
    assert_eq!(machines_of(&client).machines, [studio.clone(), vps.clone()]);

    // Stepped down: it forgets the list and says where the host moved.
    client
        .send(&relay::step_down("tailscale://vps:47471"))
        .unwrap();
    let moved = relay::MachineList {
        host: false,
        moved: Some("tailscale://vps:47471".into()),
        machines: Vec::new(),
    };
    assert_eq!(machines_of(&client), moved);
    let (late, hello) = scratch.client_greeted();
    assert!(!plain::is_host(&hello));
    assert_eq!(hello["hostMoved"], "tailscale://vps:47471");
    late.send(&relay::machines()).unwrap();
    assert_eq!(machines_of(&late), moved);
    late.send(&relay::put_machines(&[])).unwrap();
    assert_eq!(
        next(&late, "error")["message"],
        "this machine isn't the host; the host is tailscale://vps:47471"
    );

    // Made host again, it is the host and moved nowhere.
    late.send(&relay::make_host(&[vps])).unwrap();
    let again = machines_of(&late);
    assert!(again.host);
    assert_eq!(again.moved, None);
}

/// The next `sessions` whose first entry is in `state`.
fn listed_as(connection: &Connection, state: &str) -> Value {
    loop {
        let listed = next(connection, "sessions");
        if listed["sessions"][0]["state"] == state {
            return listed["sessions"][0].clone();
        }
    }
}

#[test]
fn the_list_says_what_each_agent_does_and_keeps_one_that_failed() {
    let scratch = Scratch::new("state");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let started = listed_as(&client, "idle");
    assert!(started["since"].as_u64().is_some());
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    let send =
        |id: &str, command: Value| client.send(&relay::request(&session, id, command)).unwrap();

    send("1", json!({"type": "run"}));
    let working = listed_as(&client, "working");
    send("2", json!({"type": "ask", "tag": "q1"}));
    let waiting = listed_as(&client, "waiting");
    assert!(waiting["since"].as_u64() >= working["since"].as_u64());
    // Answered, the run goes on.
    let answer = relay::answer_to(&session, "q1", &pi_rpc::UiAnswer::Confirmed(true));
    client.send(&answer).unwrap();
    listed_as(&client, "working");
    send("3", json!({"type": "settle"}));
    listed_as(&client, "idle");

    // An agent that fails stays listed, with why, and can't be attached.
    send("4", json!({"type": "crash"}));
    let failed = listed_as(&client, "error");
    assert_eq!(failed["id"], session.as_str());
    assert_eq!(failed["error"], "the agent exited with code 3");
    let second = scratch.client();
    second.send(&relay::attach(&session)).unwrap();
    let refused = next(&second, "error");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .starts_with("that session's agent stopped"),
        "{refused}"
    );
    // Closing it only unlists it.
    second.send(&relay::close(&session)).unwrap();
    loop {
        let listed = next(&second, "sessions");
        if listed["sessions"].as_array().unwrap().is_empty() {
            break;
        }
    }
}

/// The next `sessions`, its first entry once it matches `holds`.
fn listed_where(connection: &Connection, holds: impl Fn(&Value) -> bool) -> Value {
    loop {
        let listed = next(connection, "sessions");
        if holds(&listed) {
            return listed;
        }
    }
}

#[test]
fn a_session_closed_with_undo_runs_hidden_until_attached_again_or_its_time_ends() {
    let scratch = Scratch::new("undo");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    let saved = scratch.0.join("state").join("sessions.json");

    // Closed with an undo window: its agent keeps running, listed as
    // closed (out of every sidebar), and no longer saved for a restart.
    // A long window: the attach below lands within it however slow the
    // machine.
    client.send(&relay::close_undoable(&session, 60)).unwrap();
    let hidden = listed_where(&client, |l| l["sessions"][0]["closed"] == true);
    assert_eq!(hidden["sessions"][0]["id"], session.as_str());
    assert_eq!(hidden["sessions"][0]["state"], "idle");
    assert!(
        !std::fs::read_to_string(&saved)
            .unwrap_or_default()
            .contains(&session)
    );

    // Attached again within the window: the same agent, the close undone.
    // The list and the snapshot come from threads of their own.
    client.send(&relay::attach(&session)).unwrap();
    let (mut snapshot, mut listed) = (None, None);
    while snapshot.is_none() || listed.is_none() {
        let message = plain::first_message(&client, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("attached: {snapshot:?}, listed: {listed:?}"));
        match message["type"].as_str() {
            Some("snapshot") => snapshot = Some(message),
            Some("sessions") if message["sessions"][0].get("closed").is_none() => {
                listed = Some(message);
            }
            _ => {}
        }
    }
    assert_eq!(snapshot.unwrap()["messages"][0]["content"], "hello");
    assert_eq!(listed.unwrap()["sessions"][0]["id"], session.as_str());
    assert!(std::fs::read_to_string(&saved).unwrap().contains(&session));

    // Closed again and left alone: once the window ends its agent stops.
    client.send(&relay::detach(&session)).unwrap();
    next(&client, "detached");
    client.send(&relay::close_undoable(&session, 1)).unwrap();
    listed_where(&client, |l| l["sessions"][0]["closed"] == true);
    listed_where(&client, |l| l["sessions"] == json!([]));
    client.send(&relay::attach(&session)).unwrap();
    assert_eq!(
        next(&client, "error")["message"],
        "there is no such session"
    );

    // A window longer than the server keeps closed sessions is refused.
    client
        .send(&relay::open("o2", project.to_str().unwrap()))
        .unwrap();
    let other = next(&client, "opened")["session"].clone();
    client
        .send(&json!({"type": "close", "session": other, "undo": 601}))
        .unwrap();
    assert_eq!(
        next(&client, "error")["message"],
        "undo must be a whole number of seconds from 1 to 600"
    );
}

#[test]
fn an_attach_or_a_restart_within_the_undo_window_keeps_the_agent_past_its_end() {
    let scratch = Scratch::new("kept");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let cwd = project.to_str().unwrap();
    let client = scratch.client();
    let open = |id: &str| {
        client.send(&relay::open(id, cwd)).unwrap();
        next(&client, "opened")["session"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (attached, restarted) = (open("o1"), open("o2"));
    // Each undo goes right behind its close: the server reads them one
    // after the other, well within the window, whatever the test's pace.
    client.send(&relay::close_undoable(&attached, 2)).unwrap();
    client.send(&relay::attach(&attached)).unwrap();
    client.send(&relay::close_undoable(&restarted, 2)).unwrap();
    client
        .send(&relay::restart(&restarted, cwd, None, None))
        .unwrap();
    next(&client, "snapshot");
    // Past the first window's end: neither agent was stopped by it.
    std::thread::sleep(Duration::from_millis(2_500));
    // The lists announced so far, out of the way.
    while client.incoming().try_recv().is_ok() {}
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    let sessions = listed["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2, "{listed}");
    assert!(
        sessions.iter().all(|s| s.get("closed").is_none()),
        "{listed}"
    );
    // Both saved again for the server's next run.
    let saved = std::fs::read_to_string(scratch.0.join("state").join("sessions.json")).unwrap();
    assert!(
        saved.contains(&attached) && saved.contains(&restarted),
        "{saved}"
    );
    client.send(&relay::attach(&restarted)).unwrap();
    next(&client, "snapshot");
    for (id, session) in [("a", &attached), ("r", &restarted)] {
        client
            .send(&relay::request(session, id, json!({"type": "get_state"})))
            .unwrap();
        let response = next(&client, "response");
        assert_eq!(response["id"], id);
        assert_eq!(response["record"]["success"], true);
    }
}

/// A close with undo from one client while another follows the session
/// only lets go of the closing client: the agent keeps running, listed,
/// for the other, past the window.
#[test]
fn a_close_with_undo_while_another_client_follows_only_detaches_the_closing_one() {
    let scratch = Scratch::new("shared");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let (closing, other) = (scratch.client(), scratch.client());
    closing
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&closing, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    for client in [&closing, &other] {
        client.send(&relay::attach(&session)).unwrap();
        next(client, "snapshot");
    }

    closing.send(&relay::close_undoable(&session, 1)).unwrap();
    // Past the window: the agent still runs, listed and not closed.
    std::thread::sleep(Duration::from_millis(1_500));
    while other.incoming().try_recv().is_ok() {}
    other.send(&json!({"type": "list"})).unwrap();
    let listed = next(&other, "sessions");
    assert_eq!(listed["sessions"][0]["id"], session.as_str(), "{listed}");
    assert!(listed["sessions"][0].get("closed").is_none(), "{listed}");
    other
        .send(&relay::request(&session, "s", json!({"type": "get_state"})))
        .unwrap();
    assert_eq!(next(&other, "response")["record"]["success"], true);
    // The closing client was let go of.
    assert_eq!(next(&closing, "detached")["session"], session.as_str());
}

#[test]
fn a_restarted_server_brings_its_sessions_back_with_their_ids_and_conversations() {
    let scratch = Scratch::new("restore");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let gone = scratch.project().join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    let client = scratch.client();
    let open = |id: &str, folder: &Path| {
        client
            .send(&relay::open(id, folder.to_str().unwrap()))
            .unwrap();
        next(&client, "opened")["session"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let session = open("o1", &project);
    open("o2", &gone);
    assert_eq!(session.len(), 16, "{session}");
    // Its conversation file is saved once the agent names it.
    let saved = scratch.0.join("state").join("sessions.json");
    let conversation = project.join("conversation.jsonl");
    for _ in 0..200 {
        let text = std::fs::read_to_string(&saved).unwrap_or_default();
        if text.matches("conversation.jsonl").count() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    assert!(scratch.command("stop").output().unwrap().status.success());
    drop(client);
    std::fs::remove_dir_all(&gone).unwrap();

    // Started again: the same id, its conversation resumed, said to be
    // restored until it runs; the one whose folder is gone is dropped.
    let client = scratch.client();
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    let entries = listed["sessions"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{listed}");
    assert_eq!(entries[0]["id"], session.as_str());
    assert_eq!(entries[0]["title"], "project");
    assert_eq!(entries[0]["restored"], true);
    client.send(&relay::attach(&session)).unwrap();
    let snapshot = next(&client, "snapshot");
    assert_eq!(
        snapshot["messages"][0]["content"],
        format!("resumed {}", conversation.display())
    );
    client
        .send(&relay::request(&session, "1", json!({"type": "run"})))
        .unwrap();
    let working = listed_as(&client, "working");
    assert_eq!(working.get("restored"), None);

    // A new session never gets an id used before.
    client
        .send(&relay::open("o3", project.to_str().unwrap()))
        .unwrap();
    let fresh = next(&client, "opened")["session"].clone();
    assert_ne!(fresh, session.as_str());
}

#[test]
fn a_local_client_chooses_how_an_agent_starts_and_restarts_it_under_the_same_id() {
    let scratch = Scratch::new("launch");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    let prompt = scratch.0.join("instructions.md");
    let launch = relay::Launch {
        env: vec![("GENTLE_UI_MODE".into(), "chosen".into())],
        system_prompt: Some(prompt.to_string_lossy().into_owned()),
        ..relay::Launch::default()
    };
    client
        .send(&relay::open_with(
            "o1",
            project.to_str().unwrap(),
            &launch,
            None,
        ))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    // The server's own gentle-shell, with the tab's variable and the app's
    // instructions.
    assert_eq!(
        next(&client, "snapshot")["messages"][0]["content"],
        format!("chosen prompt={}", prompt.display())
    );

    // A server has no window: Agent UI events reach the agent.
    let event = json!({"type": "prompt", "message": "/gentle-ui:event {}"});
    client.send(&relay::request(&session, "e1", event)).unwrap();
    assert_eq!(next(&client, "response")["record"]["success"], true);

    // Started again, the same way, resuming its conversation: the client is
    // told, attaches again and gets the new agent.
    let conversation = project.join("conversation.jsonl");
    client
        .send(&relay::restart(
            &session,
            project.to_str().unwrap(),
            None,
            conversation.to_str(),
        ))
        .unwrap();
    assert_eq!(
        next(&client, "detached")["reason"],
        "the session's agent restarted"
    );
    client.send(&relay::attach(&session)).unwrap();
    assert_eq!(
        next(&client, "snapshot")["messages"][0]["content"],
        format!("resumed {}", conversation.display())
    );
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["sessions"][0]["id"], session.as_str());
    assert_eq!(listed["sessions"][0]["state"], "idle");
    // The launch is saved, for a restart of the server.
    let saved = std::fs::read_to_string(scratch.0.join("state").join("sessions.json")).unwrap();
    assert!(saved.contains("GENTLE_UI_MODE"), "{saved}");
}

#[test]
fn an_agent_ui_outcome_reaches_only_the_client_whose_event_it_answers() {
    let scratch = Scratch::new("uievent");
    let project = scratch.project().join("project");
    let sender = scratch.client();
    sender
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&sender, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    sender.send(&relay::attach(&session)).unwrap();
    next(&sender, "snapshot");
    let other = scratch.client();
    other.send(&relay::attach(&session)).unwrap();
    next(&other, "snapshot");

    let event =
        json!({"type": "prompt", "message": "/gentle-ui:event {\"id\":\"s\",\"version\":1}"});
    sender.send(&relay::request(&session, "e1", event)).unwrap();
    let outcome = next(&sender, "event");
    assert_eq!(outcome["record"]["widgetKey"], "gentle-ui.outcome");
    let line: Value =
        serde_json::from_str(outcome["record"]["widgetLines"][0].as_str().unwrap()).unwrap();
    assert_eq!(line, json!({"id": "s", "ok": true}));

    // The other client gets its own answer, and never the outcome before.
    other
        .send(&relay::request(&session, "p1", json!({"type": "ping"})))
        .unwrap();
    loop {
        let message = plain::first_message(&other, Duration::from_secs(10)).expect("no answer");
        assert_ne!(message["type"], "event", "{message}");
        if message["type"] == "response" {
            break;
        }
    }
}

#[test]
fn a_bridge_ends_when_its_client_goes_while_attached_to_a_quiet_agent() {
    let scratch = Scratch::new("bridge");
    let project = scratch.project().join("project");
    let first = scratch.client();
    first
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&first, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();

    // A Desktop that crashed: its bridge's input ends while it follows an
    // agent that says nothing more.
    let mut bridge = scratch
        .command("stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::{BufRead as _, Write as _};
        let mut input = bridge.stdin.take().unwrap();
        let mut output = std::io::BufReader::new(bridge.stdout.take().unwrap());
        writeln!(input, "{}", plain::hello()).unwrap();
        writeln!(input, "{}", relay::attach(&session)).unwrap();
        let mut line = String::new();
        while !line.contains("\"snapshot\"") {
            line.clear();
            assert!(output.read_line(&mut line).unwrap() > 0, "no snapshot");
        }
        drop(input);
        // Read on, so the bridge never waits on a full pipe.
        std::thread::spawn(move || while output.read_line(&mut line).is_ok_and(|n| n > 0) {});
    }
    let mut ended = None;
    for _ in 0..100 {
        ended = bridge.try_wait().unwrap();
        if ended.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if ended.is_none() {
        let _ = bridge.kill();
    }
    assert!(ended.is_some(), "the bridge outlived its client");
}

/// A loopback port nothing listens on, from 20000-29999 (no system hands
/// those out for port 0), so a parallel test can't take it first; each
/// call starts further on, so two tests of this run get different ones.
fn free_port() -> u16 {
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let start = ((std::process::id() + call * 101) % 10_000) as u16;
    (0..10_000)
        .map(|step| 20_000 + (start + step * 7) % 10_000)
        .find(|port| std::net::TcpStream::connect(("127.0.0.1", *port)).is_err())
        .expect("a free port")
}

/// Pair `identity` with `link` on its own thread: the code the device shows
/// comes on the first receiver, the outcome on the second.
fn pairing_in_background(
    link: &pi_rpc::remote::PairingLink,
    name: &str,
    identity: &pi_rpc::remote::Identity,
) -> (
    std::sync::mpsc::Receiver<String>,
    std::sync::mpsc::Receiver<anyhow::Result<(Connection, Value)>>,
) {
    let (shown, code) = std::sync::mpsc::channel();
    let (done, outcome) = std::sync::mpsc::channel();
    let (link, name, identity) = (link.clone(), name.to_string(), identity.clone());
    std::thread::spawn(move || {
        let paired = pi_rpc::remote::pair(&link, &name, &identity, move |code| {
            let _ = shown.send(code.to_string());
        });
        let _ = done.send(paired);
    });
    (code, outcome)
}

/// The device asking to pair, as the next `hosting` naming one says.
fn asked(client: &Connection) -> pi_rpc::remote::PairingRequest {
    loop {
        if let Some(request) = relay::parse_hosting(&next(client, "hosting"))
            .unwrap()
            .request
        {
            return request;
        }
    }
}

/// Revoking a paired device stops the program it runs here, with what that
/// started: its connection closes, as when it leaves.
#[test]
fn a_revoked_devices_exec_is_stopped_with_what_it_started() {
    use pi_rpc::remote::{Identity, PairingLink};

    let scratch = Scratch::new("execrevoke");
    let client = scratch.client();
    let setting = relay::HostSetting {
        enabled: true,
        address: "127.0.0.1".parse().unwrap(),
        port: free_port(),
    };
    client.send(&relay::host(Some(&setting))).unwrap();
    next(&client, "hosting");
    client.send(&relay::pair("p1", "localhost")).unwrap();
    let link = PairingLink::parse(next(&client, "pairing")["link"].as_str().unwrap()).unwrap();
    let identity = Identity::load_or_create(&scratch.0.join("phone")).unwrap();
    let (_shown, phone) = pairing_in_background(&link, "Phone", &identity);
    let request = asked(&client);
    client.send(&relay::confirm(&request.key)).unwrap();
    let (phone, _) = phone
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    phone
        .send(&exec(
            "r1",
            &project,
            &[
                "sh",
                "-c",
                "sleep 30 & echo $! > child.pid; echo $$ > sh.pid; wait",
            ],
            json!({"timeoutMs": 60_000}),
        ))
        .unwrap();
    appears(&project.join("child.pid"));
    appears(&project.join("sh.pid"));
    client.send(&relay::revoke(&identity.public_key())).unwrap();
    stopped_soon(&project.join("sh.pid"));
    stopped_soon(&project.join("child.pid"));
    drop(phone);
}

#[test]
fn a_device_pairs_with_the_server_and_only_this_machine_manages_pairing() {
    use pi_rpc::remote::{Identity, PairingLink};

    let scratch = Scratch::new("pairing");
    let client = scratch.client();
    let setting = relay::HostSetting {
        enabled: true,
        address: "127.0.0.1".parse().unwrap(),
        port: free_port(),
    };
    client.send(&relay::host(Some(&setting))).unwrap();
    let hosting = relay::parse_hosting(&next(&client, "hosting")).unwrap();
    assert_eq!(hosting.error, None);
    assert_eq!(hosting.listening.map(|a| a.port()), Some(setting.port));

    client.send(&relay::pair("p1", "localhost")).unwrap();
    let pairing = next(&client, "pairing");
    assert_eq!(pairing["id"], "p1");
    let link = PairingLink::parse(pairing["link"].as_str().unwrap()).unwrap();
    let identity = Identity::load_or_create(&scratch.0.join("phone")).unwrap();
    let (shown, phone) = pairing_in_background(&link, "Phone", &identity);

    // This machine is asked about the device, with the code the device
    // shows, and confirms it.
    let request = asked(&client);
    let code = shown.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(
        request,
        pi_rpc::remote::PairingRequest {
            name: "Phone".into(),
            key: identity.public_key(),
            code,
        }
    );
    client
        .send(&relay::confirm(&identity.public_key()))
        .unwrap();
    let (phone, hello) = phone
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    // Its hello says what the server does, as every other client's does;
    // not the machine list's role, which a paired device may not read.
    let paired_hello = json!({"type": "hello", "version": 1,
        "server": env!("CARGO_PKG_VERSION"), "closeUndo": true, "exec": true,
        "engram": true, "files": true, "login": true, "terminalSessions": true,
        "os": std::env::consts::OS});
    assert_eq!(hello, paired_hello);
    assert!(plain::runs_exec(&hello));
    assert!(plain::runs_login(&hello));
    assert!(plain::runs_engram(&hello));
    assert!(plain::runs_files(&hello));
    assert!(plain::supports_terminal_sessions(&hello));
    assert!(plain::closes_with_undo(&hello));
    // Told the new device, and no longer asked about it, in either order.
    let (mut devices, mut answered) = (Vec::new(), false);
    while devices.is_empty() || !answered {
        let message = plain::first_message(&client, Duration::from_secs(10)).expect("news");
        match message["type"].as_str() {
            Some("devices") => devices = relay::parse_devices(&message),
            Some("hosting") => answered = relay::parse_hosting(&message).unwrap().request.is_none(),
            _ => {}
        }
    }
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "Phone");
    assert_eq!(devices[0].key, identity.public_key());

    // The device drives sessions like any client, but can't pair others,
    // change the host, or stop the server.
    phone.send(&json!({"type": "list"})).unwrap();
    next(&phone, "sessions");
    // Paired by the owner, it runs commands as the owner does.
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    phone
        .send(&exec(
            "x1",
            &project,
            &["sh", "-c", "echo paired"],
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        exec_answer(&phone),
        json!({"type": "exec_result", "id": "x1", "code": 0, "stdout": "paired\n",
            "stderr": "", "truncated": false})
    );
    // And opens a terminal there, in the folder it names.
    phone
        .send(&json!({"type": "terminal_open", "id": "t1", "cwd": project, "rows": 24, "cols": 80}))
        .unwrap();
    let terminal = next(&phone, "terminal_opened")["terminal"]
        .as_str()
        .unwrap()
        .to_string();
    phone
        .send(&json!({"type": "terminal_list", "id": "t2"}))
        .unwrap();
    assert_eq!(
        next(&phone, "terminals"),
        json!({"type": "terminals", "id": "t2",
            "terminals": [{"terminal": terminal, "cwd": project}]})
    );
    phone
        .send(&json!({"type": "terminal_close", "id": "t3", "terminal": terminal}))
        .unwrap();
    next(&phone, "terminal_closed");
    // And it closes with undo as its hello says: the agent runs on hidden,
    // and attaching again undoes the close.
    phone
        .send(&relay::open("po", project.to_str().unwrap()))
        .unwrap();
    let session = next(&phone, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    phone.send(&relay::close_undoable(&session, 60)).unwrap();
    let hidden = listed_where(&phone, |l| l["sessions"][0]["closed"] == true);
    assert_eq!(hidden["sessions"][0]["id"], session.as_str());
    phone.send(&relay::attach(&session)).unwrap();
    let (mut snapshot, mut shown) = (false, false);
    while !(snapshot && shown) {
        let message = plain::first_message(&phone, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("attached: {snapshot}, listed: {shown}"));
        match message["type"].as_str() {
            Some("snapshot") => snapshot = true,
            Some("sessions") => {
                let listed = &message["sessions"][0];
                shown |= listed["id"] == session.as_str() && listed.get("closed").is_none();
            }
            _ => {}
        }
    }
    phone.send(&relay::close(&session)).unwrap();
    listed_where(&phone, |l| l["sessions"] == json!([]));
    for message in [
        relay::pair("p2", "localhost"),
        relay::host(None),
        json!({"type": "devices"}),
        relay::revoke(&devices[0].key),
        relay::confirm(&devices[0].key),
        relay::deny(&devices[0].key),
    ] {
        phone.send(&message).unwrap();
        let error = next(&phone, "error");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("only a client on this machine"),
            "{error}"
        );
    }
    phone.send(&json!({"type": "stop_server"})).unwrap();
    phone.send(&json!({"type": "list"})).unwrap();
    next(&phone, "sessions");
    // Nor make a machine the host, or read or change its machine list.
    for message in [
        relay::make_host(&[]),
        relay::machines(),
        relay::put_machines(&[]),
        relay::step_down("ssh://me@vps"),
    ] {
        phone.send(&message).unwrap();
        let error = next(&phone, "error");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .starts_with("a paired device may not"),
            "{error}"
        );
    }
    client.send(&relay::machines()).unwrap();
    assert!(!machines_of(&client).host);

    // The same setting again (the app sends it whenever it connects): the
    // device stays connected, and a code minted before can't pair.
    client.send(&relay::pair("p3", "localhost")).unwrap();
    let shown = next(&client, "pairing");
    let shown = PairingLink::parse(shown["link"].as_str().unwrap()).unwrap();
    client.send(&relay::host(Some(&setting))).unwrap();
    next(&client, "hosting");
    phone.send(&json!({"type": "list"})).unwrap();
    next(&phone, "sessions");
    let late = Identity::load_or_create(&scratch.0.join("late")).unwrap();
    assert!(pi_rpc::remote::pair(&shown, "Late", &late, |_| {}).is_err());

    // A device this machine denies is refused and not listed; confirming
    // one nobody asked for says so.
    client.send(&relay::pair("p4", "localhost")).unwrap();
    let fresh = PairingLink::parse(next(&client, "pairing")["link"].as_str().unwrap()).unwrap();
    let (_, stranger) = pairing_in_background(&fresh, "Stranger", &late);
    let request = asked(&client);
    client.send(&relay::deny(&request.key)).unwrap();
    let refused = stranger.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        format!("{:#}", refused.err().unwrap()).contains("declined"),
        "the denied device paired"
    );
    client.send(&relay::confirm(&request.key)).unwrap();
    assert_eq!(
        next(&client, "error")["message"],
        "no device is asking to pair with that key"
    );
    client.send(&json!({"type": "devices"})).unwrap();
    assert_eq!(relay::parse_devices(&next(&client, "devices")).len(), 1);

    // A restarted server listens again, and knows the device.
    assert!(scratch.command("stop").output().unwrap().status.success());
    drop((client, phone));
    let client = scratch.client();
    client.send(&relay::host(None)).unwrap();
    let hosting = relay::parse_hosting(&next(&client, "hosting")).unwrap();
    assert_eq!(hosting.listening.map(|a| a.port()), Some(setting.port));
    let (phone, hello) =
        pi_rpc::remote::connect("127.0.0.1", setting.port, &link.fingerprint, &identity).unwrap();
    assert_eq!(hello, paired_hello);

    // Revoked, its connection closes.
    client.send(&relay::revoke(&identity.public_key())).unwrap();
    // (Its connecting sent the list too.)
    while !relay::parse_devices(&next(&client, "devices")).is_empty() {}
    let incoming = phone.incoming();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while incoming.recv_blocking().is_ok() {
        assert!(std::time::Instant::now() < deadline, "still open");
    }

    // Off, it stops listening.
    let off = relay::HostSetting {
        enabled: false,
        ..setting
    };
    client.send(&relay::host(Some(&off))).unwrap();
    let hosting = relay::parse_hosting(&next(&client, "hosting")).unwrap();
    assert_eq!(hosting.listening, None);
    assert!(
        pi_rpc::remote::connect("127.0.0.1", setting.port, &link.fingerprint, &identity).is_err()
    );
}

/// `gentle-shell-server list` as a person or a script runs it.
fn list(scratch: &Scratch, json: bool) -> std::process::Output {
    let mut command = scratch.command("list");
    if json {
        command.arg("--json");
    }
    command.output().unwrap()
}

#[test]
fn list_names_this_machines_sessions_and_fails_when_no_server_answers() {
    let scratch = Scratch::new("list");
    let none = list(&scratch, false);
    assert!(!none.status.success());
    let said = String::from_utf8_lossy(&none.stderr);
    assert!(said.contains("no server runs here"), "{said}");
    // It doesn't start one to answer.
    let status = scratch.command("status").output().unwrap();
    assert!(String::from_utf8_lossy(&status.stdout).starts_with("not running"));

    let client = scratch.client();
    let empty = list(&scratch, true);
    assert!(empty.status.success());
    assert_eq!(String::from_utf8_lossy(&empty.stdout).trim(), "[]");

    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let cwd = project.to_str().unwrap();
    client.send(&relay::open("o1", cwd)).unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    let listed = list(&scratch, true);
    assert!(listed.status.success());
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(
        listed,
        json!([{"id": session, "state": "idle", "title": "project", "cwd": cwd}])
    );
    let table = list(&scratch, false);
    assert!(table.status.success());
    let table = String::from_utf8_lossy(&table.stdout);
    let row = table.lines().find(|line| line.starts_with(&session));
    let row = row.unwrap_or_else(|| panic!("no row for {session}: {table}"));
    let columns: Vec<&str> = row.split_whitespace().collect();
    assert_eq!(columns, [session.as_str(), "idle", "project", cwd]);
}

/// `gentle-shell-server rpc <session>` as a Pi RPC client runs it: lines go
/// to its stdin, and each line of its stdout must be a JSON record.
struct Bridge {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    lines: std::sync::mpsc::Receiver<Value>,
}

impl Bridge {
    fn start(scratch: &Scratch, session: &str) -> Self {
        let mut child = scratch
            .command("rpc")
            .arg(session)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = std::io::BufReader::new(child.stdout.take().unwrap());
        let (sent, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            for line in output.lines() {
                let line = line.unwrap();
                let record = serde_json::from_str(&line)
                    .unwrap_or_else(|_| panic!("not a JSON record: {line}"));
                if sent.send(record).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            input,
            lines,
        }
    }

    fn send(&mut self, line: &str) {
        use std::io::Write as _;
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    /// The next line it writes, within ten seconds.
    fn next(&self) -> Value {
        self.lines
            .recv_timeout(Duration::from_secs(10))
            .expect("no line came")
    }

    fn close_input(&mut self) {
        drop(self.input.take());
    }

    /// How it ended, within ten seconds, and what it said on stderr.
    fn wait(mut self) -> (std::process::ExitStatus, String) {
        let mut status = None;
        for _ in 0..100 {
            status = self.child.try_wait().unwrap();
            if status.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let Some(status) = status else {
            let _ = self.child.kill();
            panic!("the bridge did not end");
        };
        let mut said = String::new();
        use std::io::Read as _;
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        (status, said)
    }
}

#[test]
fn rpc_speaks_pi_rpc_for_one_session_as_one_more_attachment() {
    let scratch = Scratch::new("rpc");
    let project = scratch.project().join("project");
    let first = scratch.client();
    first
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&first, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    first.send(&relay::attach(&session)).unwrap();
    next(&first, "snapshot");
    let ask = json!({"type": "ask", "tag": "q1"});
    first.send(&relay::request(&session, "r1", ask)).unwrap();
    next(&first, "response");

    let mut bridge = Bridge::start(&scratch, &session);
    // The question already open comes first, as Pi asks it; the
    // conversation doesn't (a client asks with get_messages).
    let asked = bridge.next();
    assert_eq!(asked["type"], "extension_ui_request", "{asked}");
    assert_eq!(asked["id"], "q1");
    assert_eq!(asked["method"], "confirm");

    // A command comes back under the client's own id.
    bridge.send(r#"{"id":"a","type":"get_state"}"#);
    let state = bridge.next();
    assert_eq!(state["type"], "response", "{state}");
    assert_eq!(state["id"], "a");
    assert_eq!(state["success"], true);
    assert_eq!(state["data"]["isStreaming"], false);

    // A line that isn't JSON gets Pi's parse error, and the bridge goes on.
    bridge.send("not json");
    let refused = bridge.next();
    assert_eq!(refused["type"], "response", "{refused}");
    assert_eq!(refused["command"], "parse");
    assert_eq!(refused["success"], false);
    assert!(refused.get("id").is_none(), "{refused}");
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .starts_with("Failed to parse command: "),
        "{refused}"
    );
    // A command the server refuses is a failed response, under its id.
    bridge.send(r#"{"id":"c","type":"prompt","message":"/gentle:desktop {}"}"#);
    let refused = bridge.next();
    assert_eq!(refused["type"], "response", "{refused}");
    assert_eq!(refused["id"], "c");
    assert_eq!(refused["command"], "prompt");
    assert_eq!(refused["success"], false);
    assert_eq!(
        refused["error"],
        "Desktop channel requests are sent as desktop messages"
    );

    // The agent's records go out as it writes them.
    bridge.send(r#"{"id":"b","type":"ask","tag":"q2"}"#);
    let asked = bridge.next();
    assert_eq!(asked["type"], "extension_ui_request", "{asked}");
    assert_eq!(asked["id"], "q2");
    assert_eq!(bridge.next()["id"], "b");

    // Its answer to a question is the relay's answer: every client sees it
    // resolved.
    bridge.send(r#"{"type":"extension_ui_response","id":"q1","confirmed":true}"#);
    assert_eq!(next(&first, "resolved")["id"], "q1");

    // Its input ends: it detaches, and the agent runs on for the others.
    bridge.close_input();
    let (status, said) = bridge.wait();
    assert!(status.success(), "{status}: {said}");
    let listed: Value = serde_json::from_slice(&list(&scratch, true).stdout).unwrap();
    assert_eq!(listed[0]["id"], session.as_str(), "{listed}");
    first
        .send(&relay::request(
            &session,
            "r2",
            json!({"type": "get_state"}),
        ))
        .unwrap();
    assert_eq!(next(&first, "response")["id"], "r2");

    // Interrupted, it detaches too. Only the question still open comes.
    // Unix only: Windows has no SIGINT for it to catch.
    #[cfg(unix)]
    {
        let bridge = Bridge::start(&scratch, &session);
        assert_eq!(bridge.next()["id"], "q2");
        let interrupted = Command::new("kill")
            .args(["-INT", &bridge.child.id().to_string()])
            .status()
            .unwrap();
        assert!(interrupted.success());
        let (status, said) = bridge.wait();
        assert!(status.success(), "{status}: {said}");
    }

    // Input that ends right after a command still gets its response.
    let mut bridge = Bridge::start(&scratch, &session);
    bridge.send(r#"{"id":"d","type":"get_state"}"#);
    bridge.close_input();
    assert_eq!(bridge.next()["id"], "q2");
    assert_eq!(bridge.next()["id"], "d");
    let (status, said) = bridge.wait();
    assert!(status.success(), "{status}: {said}");

    // A session that ends ends its bridge, which says so.
    let bridge = Bridge::start(&scratch, &session);
    assert_eq!(bridge.next()["id"], "q2");
    first.send(&relay::close(&session)).unwrap();
    let (status, said) = bridge.wait();
    assert!(!status.success());
    assert!(
        said.contains(&format!(
            "session {session} ended: the session's agent stopped"
        )),
        "{said}"
    );
}

#[test]
fn rpc_to_a_session_that_is_not_there_fails_after_starting_the_server() {
    let scratch = Scratch::new("rpcx");
    let output = scratch.command("rpc").arg("nope").output().unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("there is no such session"), "{said}");
    assert!(output.stdout.is_empty());
    let status = scratch.command("status").output().unwrap();
    assert!(String::from_utf8_lossy(&status.stdout).starts_with("running"));
}

/// A request to phone access on loopback `port` under `prefix`, as `tailscale serve`
/// forwards one when `login` is given: its status and JSON body (null when
/// it isn't JSON).
fn http(
    (port, prefix): (u16, &str),
    method: &str,
    target: &str,
    login: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    use std::io::{Read as _, Write as _};
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(40)))
        .unwrap();
    // As the client sends it.
    let kind = if body.is_some() {
        "Content-Type: application/json\r\n"
    } else {
        ""
    };
    let body = body.map(Value::to_string).unwrap_or_default();
    let login = login
        .map(|login| format!("Tailscale-User-Login: {login}\r\n"))
        .unwrap_or_default();
    write!(
        socket,
        "{method} /{prefix}{target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{login}{kind}\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    if target.starts_with("/api/") {
        assert!(head.contains("Cache-Control: no-store"), "{head}");
    }
    assert!(!head.contains("Access-Control"), "{head}");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

/// `request` as sent to phone access on loopback `port`: the answer, as
/// much of it as came within five seconds (empty when the connection was
/// closed or reset first).
fn raw(port: u16, request: &str) -> String {
    use std::io::{Read as _, Write as _};
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let _ = socket.write_all(request.as_bytes());
    let mut answer = Vec::new();
    let _ = socket.read_to_end(&mut answer);
    String::from_utf8_lossy(&answer).into_owned()
}

/// A Server-Sent Events stream of phone access.
struct Events(std::io::BufReader<std::net::TcpStream>);

impl Events {
    fn open(phone: (u16, &str), target: &str) -> Self {
        Self::open_with_login(phone, target, None)
    }

    fn open_with_login((port, prefix): (u16, &str), target: &str, login: Option<&str>) -> Self {
        use std::io::{BufRead as _, Write as _};
        let login = login
            .map(|login| format!("Tailscale-User-Login: {login}\r\n"))
            .unwrap_or_default();
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        write!(
            socket,
            "GET /{prefix}{target} HTTP/1.1\r\nHost: localhost:{port}\r\n{login}\r\n"
        )
        .unwrap();
        let mut reader = std::io::BufReader::new(socket);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Type: text/event-stream"), "{head}");
        Self(reader)
    }

    /// The next event's name and data.
    fn next(&mut self) -> (String, Value) {
        use std::io::BufRead as _;
        let (mut name, mut data) = (String::new(), Value::Null);
        loop {
            let mut line = String::new();
            assert!(self.0.read_line(&mut line).unwrap() > 0, "the stream ended");
            let line = line.trim_end_matches('\n');
            if let Some(event) = line.strip_prefix("event: ") {
                name = event.to_string();
            } else if let Some(json) = line.strip_prefix("data: ") {
                data = serde_json::from_str(json).unwrap();
            } else if line.is_empty() && !name.is_empty() {
                return (name, data);
            }
        }
    }

    /// The next event called `name`, others skipped.
    fn next_of(&mut self, name: &str) -> Value {
        loop {
            let (event, data) = self.next();
            if event == name {
                return data;
            }
        }
    }
}

/// How phone access stands, from the next `hosting`.
fn web_of(connection: &Connection) -> relay::WebStatus {
    relay::WebStatus::parse(&next(connection, "hosting")).expect("hosting says web")
}

/// Phone access on the host: the machines with their sessions, a session's
/// snapshot then its records, commands and answers through the hub, and
/// starting a session in a folder browsed there.
#[test]
fn phone_access_streams_machines_and_sessions_and_drives_them() {
    let scratch = Scratch::new("web");
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .arg("--web-local")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!((web.on, web.port, web.error), (true, port, None));
    let port = (port, web.prefix.as_str());
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let project = project.to_str().unwrap();
    client.send(&relay::open("o1", project)).unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();

    // The client.
    let (status, _) = http(port, "GET", "/", None, None);
    assert_eq!(status, 200);

    // This machine, the host, with its session.
    let mut events = Events::open(port, "/api/events");
    let this = loop {
        let machines = events.next_of("machines");
        let this = machines[0].clone();
        if this["sessions"][0]["id"] == session.as_str() {
            break this;
        }
    };
    assert_eq!(this["id"], "this");
    assert_eq!(
        (&this["host"], &this["status"], &this["os"]),
        (
            &json!(true),
            &json!("connected"),
            &json!(std::env::consts::OS)
        )
    );
    assert!(this["lastSeen"].is_u64(), "{this}");
    let listed = &this["sessions"][0];
    assert_eq!(
        (&listed["title"], &listed["cwd"], &listed["state"]),
        (&json!("project"), &json!(project), &json!("idle"))
    );
    assert_eq!(
        (&listed["error"], &listed["restored"]),
        (&json!(null), &json!(false))
    );
    assert!(listed["since"].is_u64());

    // Its snapshot, then its records.
    let mut viewing = Events::open(
        port,
        &format!("/api/session?machine=this&session={session}"),
    );
    let snapshot = viewing.next_of("snapshot");
    assert_eq!(snapshot["messages"][0]["content"], "hello");
    assert_eq!(snapshot["questions"], json!([]));
    assert_eq!(snapshot["state"]["isStreaming"], false);

    let command = |command: Value| {
        let body = json!({"machine": "this", "session": session, "command": command});
        http(port, "POST", "/api/command", None, Some(&body))
    };
    let (status, state) = command(json!({"type": "get_state"}));
    assert_eq!(status, 200);
    assert_eq!(state["success"], true);
    assert!(
        state["data"]["sessionFile"]
            .as_str()
            .unwrap()
            .ends_with("conversation.jsonl")
    );
    assert_eq!(command(json!({"type": "run"})).1["success"], true);
    assert_eq!(viewing.next_of("record")["type"], "agent_start");
    // The machines say it works.
    loop {
        if events.next_of("machines")[0]["sessions"][0]["state"] == "working" {
            break;
        }
    }

    // A question, answered from the phone.
    assert_eq!(
        command(json!({"type": "ask", "tag": "q1"})).1["success"],
        true
    );
    let asked = viewing.next_of("record");
    assert_eq!(
        (&asked["type"], &asked["id"]),
        (&json!("extension_ui_request"), &json!("q1"))
    );
    let answer = |answer: Value| {
        let mut body = json!({"machine": "this", "session": session, "id": "q1"});
        body.as_object_mut()
            .unwrap()
            .extend(answer.as_object().unwrap().clone());
        http(port, "POST", "/api/answer", None, Some(&body))
    };
    assert_eq!(
        answer(json!({"value": "x"})),
        (
            200,
            json!({"error": "that answer does not fit the question"})
        )
    );
    assert_eq!(
        answer(json!({"confirmed": true})),
        (200, json!({"ok": true}))
    );
    assert_eq!(viewing.next_of("resolved"), json!({"id": "q1"}));

    // A command with no stream open attaches for itself.
    drop(viewing);
    assert_eq!(command(json!({"type": "get_state"})).1["success"], true);
    // A refusal is a failed response.
    let refused = command(json!({"type": "prompt", "message": "/gentle:desktop {}"}));
    assert_eq!((refused.0, &refused.1["success"]), (200, &json!(false)));

    // A Desktop request, answered by the session's extension; only those
    // offered to the phone.
    let desktop = |method: &str, params: Value| {
        let body =
            json!({"machine": "this", "session": session, "method": method, "params": params});
        http(port, "POST", "/api/desktop", None, Some(&body))
    };
    let (status, jobs) = desktop("list_jobs", json!({}));
    assert_eq!(status, 200, "{jobs}");
    assert_eq!(
        (&jobs["ok"], &jobs["data"]["jobs"]),
        (&json!(true), &json!([]))
    );
    assert_eq!(desktop("set_config", json!({})).0, 403);

    // Notifications: the key to subscribe with, a subscription kept and
    // dropped, and a yes/no question approved from a notification.
    let (status, push) = http(port, "GET", "/api/push", None, None);
    assert_eq!(status, 200, "{push}");
    let key = push["key"].as_str().unwrap().to_string();
    assert_eq!((key.len(), push["subscribed"].clone()), (87, json!(false)));
    let subscription = json!({"endpoint": "https://push.invalid/send/1", "keys": {
        "p256dh": key, "auth": "BTBZMqHH6r4Tts7J_aSIgg"}});
    let body = json!({"subscribe": subscription});
    assert_eq!(
        http(port, "POST", "/api/push", None, Some(&body)).1,
        json!({"ok": true})
    );
    let kept = http(
        port,
        "GET",
        "/api/push?endpoint=https%3A%2F%2Fpush.invalid%2Fsend%2F1",
        None,
        None,
    )
    .1;
    assert_eq!(kept["subscribed"], true);
    let body = json!({"subscribe": {"endpoint": "http://push.invalid/x", "keys": {}}});
    assert_eq!(http(port, "POST", "/api/push", None, Some(&body)).0, 400);
    let body = json!({"unsubscribe": "https://push.invalid/send/1"});
    assert_eq!(
        http(port, "POST", "/api/push", None, Some(&body)).1,
        json!({"ok": true})
    );
    let approve = |id: &str, confirmed: bool| {
        let body = json!({"machine": "this", "session": session, "id": id, "confirmed": confirmed});
        http(port, "POST", "/api/approve", None, Some(&body))
    };
    let stale = json!({"error": "that question was answered or replaced; open the session"});
    assert_eq!(approve("q1", true).1, stale);
    // A test goes to the phone that asked only, and says when it failed.
    let body = json!({"test": "https://push.invalid/send/1"});
    assert_eq!(
        http(port, "POST", "/api/push", None, Some(&body)).1["error"],
        "this phone isn't subscribed"
    );
    assert_eq!(
        command(json!({"type": "ask", "tag": "q9"})).1["success"],
        true
    );
    loop {
        if events.next_of("machines")[0]["sessions"][0]["state"] == "waiting" {
            break;
        }
    }
    // Only the question the notification named: never another one.
    assert_eq!(approve("q8", true).1, stale);
    assert_eq!(approve("q9", false), (200, json!({"ok": true})));
    assert_eq!(approve("q9", false).1, stale, "answered once");
    assert_eq!(desktop("get_config", json!({"store": "settings"})).0, 403);

    // A message with an image may be larger than any other request.
    let image = "A".repeat(1_200_000);
    let sent = command(
        json!({"type": "prompt", "message": "look", "images": [{"type": "image", "mimeType": "image/png", "data": image}]}),
    );
    assert_eq!((sent.0, &sent.1["success"]), (200, &json!(true)));
    // Anywhere else, a body that large is refused before it is read.
    {
        use std::io::{Read as _, Write as _};
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", port.0)).unwrap();
        write!(
            socket,
            "POST /{}/api/open HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\n\
             Content-Length: 2000000\r\n\r\n",
            port.1, port.0
        )
        .unwrap();
        let mut answer = String::new();
        let _ = socket.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    }

    // A folder, and a session started there.
    let (status, folder) = http(
        port,
        "GET",
        &format!(
            "/api/browse?machine=this&path={}",
            project.replace('/', "%2F")
        ),
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(
        (&folder["type"], &folder["path"]),
        (&json!("folder"), &json!(project))
    );
    let (status, opened) = http(
        port,
        "POST",
        "/api/open",
        None,
        Some(&json!({"machine": "this", "cwd": project})),
    );
    assert_eq!(status, 200);
    let second = opened["session"].as_str().unwrap().to_string();
    assert_ne!(second, session);
    loop {
        let machines = events.next_of("machines");
        let sessions = machines[0]["sessions"].as_array().unwrap().clone();
        if sessions.iter().any(|s| s["id"] == second.as_str()) {
            break;
        }
    }

    // What isn't there says so.
    let (status, missing) = http(port, "GET", "/api/browse?machine=nope", None, None);
    assert_eq!(status, 404);
    assert!(missing["error"].is_string());
    let mut gone = Events::open(port, "/api/session?machine=this&session=nope");
    assert_eq!(gone.next_of("ended")["reason"], "there is no such session");
    assert_eq!(http(port, "GET", "/nothing", None, None).0, 404);
    assert_eq!(http(port, "GET", "/api/command", None, None).0, 405);

    // Closed from the phone while the phone still reads it: its agent
    // stops and it leaves the list.
    let mut reading = Events::open(port, &format!("/api/session?machine=this&session={second}"));
    reading.next_of("snapshot");
    let target = json!({"machine": "this", "session": second});
    assert_eq!(
        http(port, "POST", "/api/close", None, Some(&target)),
        (200, json!({"ok": true}))
    );
    assert!(reading.next_of("ended")["reason"].is_string());
    for _ in 0..50 {
        let machines = events.next_of("machines");
        let sessions = machines[0]["sessions"].as_array().unwrap().clone();
        if sessions.iter().all(|s| s["id"] != second.as_str()) {
            return;
        }
    }
    panic!("the closed session is still listed");
}

/// Phone access has no way to run a program on the machine: no route of
/// its own, and an `exec` sent as a session's command or a Desktop request
/// runs nothing. Nor to read its Engram (`engram`): no route, no Desktop
/// method.
#[test]
fn phone_access_has_no_way_to_run_a_program() {
    let scratch = Scratch::new("webexec");
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .arg("--web-local")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!((web.on, web.error), (true, None));
    let port = (port, web.prefix.as_str());
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    let sent = exec("p1", &project, &["touch", "ran"], json!({}));

    let (status, _) = http(port, "POST", "/api/exec", None, Some(&sent));
    assert_eq!(status, 404);
    let body = json!({"machine": "this", "session": session, "command": sent});
    let (status, _) = http(port, "POST", "/api/command", None, Some(&body));
    assert_eq!(status, 200, "goes to the agent, as any command");
    let body = json!({"machine": "this", "session": session, "method": "exec",
        "params": sent});
    let (status, _) = http(port, "POST", "/api/desktop", None, Some(&body));
    assert_eq!(status, 403);
    let read = json!({"type": "engram", "id": "m1", "read": {"kind": "recent", "limit": 5}});
    for method in ["GET", "POST"] {
        let (status, _) = http(port, method, "/api/engram", None, Some(&read));
        assert_eq!(status, 404, "{method}");
    }
    let body = json!({"machine": "this", "session": session, "method": "engram",
        "params": read});
    let (status, _) = http(port, "POST", "/api/desktop", None, Some(&body));
    assert_eq!(status, 403);
    // Nor to read its files (`fs_list`, `fs_read`).
    let path = project.to_str().unwrap();
    for read in [
        relay::fs_list("f1", path, true),
        relay::fs_read("f2", path, 10),
    ] {
        for route in ["/api/fs", "/api/fs_list", "/api/fs_read"] {
            for method in ["GET", "POST"] {
                let (status, _) = http(port, method, route, None, Some(&read));
                assert_eq!(status, 404, "{method} {route}");
            }
        }
        let body = json!({"machine": "this", "session": session,
            "method": read["type"], "params": read});
        let (status, _) = http(port, "POST", "/api/desktop", None, Some(&body));
        assert_eq!(status, 403, "{read}");
    }
    // The machine's own client still runs one: had one of those run, its
    // file would be there by now.
    client
        .send(&exec("p2", &project, &["touch", "after"], json!({})))
        .unwrap();
    assert_eq!(exec_answer(&client)["id"], "p2");
    assert!(project.join("after").exists());
    assert!(!project.join("ran").exists());
}

/// Phone access has no way to a terminal either: no route, no Desktop
/// method, and a terminal request sent as an agent command goes to the
/// agent, never to the server's terminals.
#[test]
fn phone_access_has_no_way_to_open_a_terminal() {
    let scratch = Scratch::new("webterm");
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .arg("--web-local")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!((web.on, web.error), (true, None));
    let port = (port, web.prefix.as_str());
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    let open = json!({"type": "terminal_open", "id": "p1", "cwd": project,
        "rows": 24, "cols": 80});

    for path in ["/api/terminal", "/api/terminal_open", "/api/terminals"] {
        let (status, _) = http(port, "POST", path, None, Some(&open));
        assert_eq!(status, 404, "{path}");
    }
    let body = json!({"machine": "this", "session": session, "command": open});
    let (status, _) = http(port, "POST", "/api/command", None, Some(&body));
    assert_eq!(status, 200, "goes to the agent, as any command");
    for method in ["terminal_open", "terminal_list", "terminal_input"] {
        let body = json!({"machine": "this", "session": session, "method": method,
            "params": open});
        let (status, _) = http(port, "POST", "/api/desktop", None, Some(&body));
        assert_eq!(status, 403, "{method}");
    }
    // None of those opened one.
    client
        .send(&json!({"type": "terminal_list", "id": "l1"}))
        .unwrap();
    assert_eq!(
        next(&client, "terminals"),
        json!({"type": "terminals", "id": "l1", "terminals": []})
    );
}

#[test]
fn phone_private_bot_intake_is_owner_only_and_only_records_queued_work() {
    let scratch = Scratch::new("webbots");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());
    let owner = Some("me@example.com");
    let mut events = Events::open_with_login(phone, "/api/events", owner);
    while events.next_of("machines")[0]["status"] != "connected" {}
    let index = raw(
        port,
        &format!(
            "GET /{}/ HTTP/1.1\r\nHost: localhost:{port}\r\nTailscale-User-Login: me@example.com\r\n\r\n",
            web.prefix
        ),
    );
    let (_, texts) = index
        .split_once("<script id=\"bot-text\" type=\"application/json\">")
        .unwrap();
    let texts: Value = serde_json::from_str(texts.split_once("</script>").unwrap().0).unwrap();
    assert_eq!(texts["en"]["phone.bots.queued"], "Queued");
    assert_eq!(texts["es"]["phone.bots.queued"], "En cola");

    let bots = "/api/bots?machine=this";
    let assignments = "/api/bot-assignments";
    let history = format!("{assignments}?machine=this&botId={}", bot.as_str().unwrap());
    let empty = (
        200,
        json!({"machine": "this", "botId": bot, "assignments": [], "runs": {}}),
    );
    let payload = json!({"machine": "this", "botId": bot, "submissionId": "phone-1", "text": "Notes for later."});
    let get = |path| http(phone, "GET", path, owner, None);
    let submit = |body: &Value| http(phone, "POST", assignments, owner, Some(body));
    assert_eq!(
        get(bots),
        (
            200,
            json!({"machine": "this", "bots": [{
                "id": bot, "name": "Notes",
                "cwd": dunce::canonicalize(scratch.project().join("project")).unwrap(),
                "instructions": " Summarize notes.\nKeep the links. ",
            }]})
        )
    );
    assert_eq!(get(&history), empty);
    let non_owner = Some("user8@example.com");
    let denied = (
        403,
        json!({"error": "user8@example.com is not this machine's owner in Tailscale"}),
    );
    assert_eq!(http(phone, "GET", bots, non_owner, None), denied);
    assert_eq!(http(phone, "GET", &history, non_owner, None), denied);
    assert_eq!(
        http(phone, "POST", assignments, non_owner, Some(&payload)),
        denied
    );
    assert_eq!(
        http(phone, "GET", bots, None, None),
        (
            403,
            json!({"error": "phone access answers through tailscale serve, to this machine's owner"})
        )
    );
    assert_eq!(
        http((port, "api"), "GET", "/bots?machine=this", owner, None).0,
        404
    );

    let raw_post = |headers: &str, body: &str, length: usize| {
        let response = raw(
            port,
            &format!(
                "POST /{}{assignments} HTTP/1.1\r\nHost: localhost:{port}\r\nTailscale-User-Login: me@example.com\r\n{headers}\
             Content-Length: {length}\r\n\r\n{body}",
                web.prefix
            ),
        );
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(head.contains("Cache-Control: no-store"));
        (
            head.split(' ').nth(1).unwrap().parse::<u16>().unwrap(),
            serde_json::from_str::<Value>(body).unwrap(),
        )
    };
    let body = payload.to_string();
    let json_header = "Content-Type: application/json\r\n";
    assert_eq!(
        raw_post(
            &format!("{json_header}Origin: https://elsewhere.invalid\r\n"),
            &body,
            body.len()
        ),
        (
            403,
            json!({"error": "phone access answers only its own pages"})
        )
    );
    assert_eq!(
        raw_post("Content-Type: text/plain\r\n", &body, body.len()),
        (
            415,
            json!({"error": "a request body must be application/json"})
        )
    );
    assert_eq!(
        raw_post(json_header, "", 1024 * 1024 + 1),
        (413, json!({"error": "a body may be at most 1048576 bytes"}))
    );

    let mut invalid = payload.clone();
    invalid["command"] = json!({"type": "open"});
    assert_eq!(
        submit(&invalid),
        (
            400,
            json!({"error": "expected only machine, botId, submissionId and text"})
        )
    );
    let mut invalid = payload.clone();
    invalid["text"] = json!(" ");
    assert_eq!(
        submit(&invalid),
        (
            200,
            json!({"error": "text must be nonblank text of up to 8192 bytes without NUL"})
        )
    );
    assert_eq!(get(&history), empty);

    let (status, confirmed) = submit(&payload);
    assert_eq!(status, 200);
    let assignment = confirmed["assignment"].clone();
    assert_eq!(assignment["id"].as_str().unwrap().len(), 16);
    assert_eq!(
        confirmed,
        json!({"machine": "this", "assignment": {
            "id": assignment["id"], "botId": bot, "submissionId": "phone-1",
            "text": "Notes for later.", "state": "queued"
        }})
    );
    assert_eq!(submit(&payload), (200, confirmed));
    let mut deliberate = payload.clone();
    deliberate["submissionId"] = json!("phone-2");
    let (status, second) = submit(&deliberate);
    assert_eq!(status, 200);
    assert_ne!(second["assignment"]["id"], assignment["id"]);
    let queued = json!({"state": "queued", "sessionId": null, "sessionAvailable": false});
    let mut runs = serde_json::Map::new();
    for record in [&assignment, &second["assignment"]] {
        runs.insert(record["id"].as_str().unwrap().into(), queued.clone());
    }
    assert_eq!(
        get(&history),
        (
            200,
            json!({"machine": "this", "botId": bot,
        "assignments": [assignment, second["assignment"]], "runs": runs})
        )
    );
    assert_assignment_list(&client, &bot, &[assignment, second["assignment"].clone()]);
    assert_eq!(
        bot_request(&client, &json!({"type": "list"})),
        json!({"type": "sessions", "sessions": []})
    );
}

#[test]
fn phone_private_bot_run_requires_owner_start_and_keeps_native_consent() {
    let scratch = Scratch::new("webrun");
    let project = scratch.0.join("project");
    bot_launcher(&scratch);
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let relay = scratch.client();
    let bot = assignment_bot(&scratch, &relay);
    let assignment =
        submitted_assignment(&relay, &assignment_submit(&bot, "one", "one", "Read notes"));
    relay.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&relay);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());
    let owner = Some("me@example.com");
    let mut events = Events::open_with_login(phone, "/api/events", owner);
    while events.next_of("machines")[0]["status"] != "connected" {}

    let route = "/api/bot-assignment-run";
    let id = assignment["id"].as_str().unwrap();
    let query = format!(
        "{route}?machine=this&botId={}&assignmentId={id}",
        bot.as_str().unwrap()
    );
    let payload = json!({"machine": "this", "botId": bot, "assignmentId": id});
    let status = || http(phone, "GET", &query, owner, None);
    let start = || http(phone, "POST", route, owner, Some(&payload));
    let run = |state: &str, session: &Value, available: bool| {
        (
            200,
            json!({"machine": "this", "botId": bot, "assignmentId": id,
            "state": state, "sessionId": session, "sessionAvailable": available}),
        )
    };
    assert_eq!(status(), run("queued", &Value::Null, false));
    let other = Some("user8@example.com");
    let denied = (
        403,
        json!({"error": "user8@example.com is not this machine's owner in Tailscale"}),
    );
    assert_eq!(http(phone, "GET", &query, other, None), denied);
    assert_eq!(http(phone, "POST", route, other, Some(&payload)), denied);
    let body = payload.to_string();
    let crossed = raw(
        port,
        &format!(
            "POST /{}{route} HTTP/1.1\r\nHost: localhost:{port}\r\nTailscale-User-Login: me@example.com\r\nOrigin: https://elsewhere.invalid\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            web.prefix,
            body.len()
        ),
    );
    assert!(crossed.starts_with("HTTP/1.1 403 "), "{crossed}");
    assert_eq!(
        serde_json::from_str::<Value>(crossed.split_once("\r\n\r\n").unwrap().1).unwrap(),
        json!({"error": "phone access answers only its own pages"})
    );
    let mut invalid = payload.clone();
    invalid["launch"] = json!({});
    assert_eq!(
        http(phone, "POST", route, owner, Some(&invalid)),
        (
            400,
            json!({"error": "expected only machine, botId and assignmentId"})
        )
    );
    assert_eq!(
        http(
            phone,
            "GET",
            &format!("{route}?machine=this&botId={}", bot.as_str().unwrap()),
            owner,
            None
        ),
        (400, json!({"error": "assignmentId is required"}))
    );
    assert_eq!(
        http(phone, "PUT", route, owner, None),
        (405, json!({"error": "that method is not served there"}))
    );
    assert_eq!(status(), run("queued", &Value::Null, false));
    assert_eq!(
        bot_request(&relay, &json!({"type": "list"})),
        json!({"type": "sessions", "sessions": []})
    );
    assert!(!project.join("bot-launches").exists());

    let started = start();
    let session = &started.1["sessionId"];
    let sid = session.as_str().unwrap_or_else(|| panic!("{started:?}"));
    let delivered = run("delivered", session, true);
    assert_eq!(started, delivered);
    assert_eq!(status(), delivered);
    assert_eq!(start(), delivered);
    let mut opened = Events::open_with_login(
        phone,
        &format!("/api/session?machine=this&session={sid}"),
        owner,
    );
    let snapshot = opened.next_of("snapshot");
    assert_eq!(snapshot["messages"][0]["content"], "normal snapshot");
    assert_eq!(snapshot["questions"][0]["id"], "consent");
    assert!(!project.join("bot-answers").exists());
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\n"
    );
    let prompts = std::fs::read_to_string(project.join("bot-prompts")).unwrap();
    assert_eq!(prompts.lines().count(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(prompts.trim_end()).unwrap()["message"],
        "Bot instructions:\n Summarize notes.\nKeep the links. \n\nAssignment:\nRead notes"
    );
    // The phone's list carries the same run, and what its session does now.
    let history = format!(
        "/api/bot-assignments?machine=this&botId={}",
        bot.as_str().unwrap()
    );
    let (code, listed) = http(phone, "GET", &history, owner, None);
    assert_eq!(code, 200);
    assert_eq!(
        listed["runs"],
        json!({id: {"state": "delivered", "sessionId": session,
            "sessionAvailable": true, "activity": "waiting"}})
    );
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\n"
    );
    assert_assignment_list(&scratch.client(), &bot, std::slice::from_ref(&assignment));
}

#[test]
fn phone_private_bot_daily_rule_is_owner_only_and_forwards_to_the_relay() {
    let scratch = Scratch::new("webdaily");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let relay = scratch.client();
    let bot = assignment_bot(&scratch, &relay);
    relay.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&relay);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());
    let owner = Some("me@example.com");
    let mut events = Events::open_with_login(phone, "/api/events", owner);
    while events.next_of("machines")[0]["status"] != "connected" {}

    let route = "/api/bot-daily";
    let query = format!("{route}?machine=this&botId={}", bot.as_str().unwrap());
    let daily = json!({"workKey": "daily", "text": "Review the daily notes."});
    let set = |daily: &Value| json!({"machine": "this", "botId": bot, "daily": daily});
    let rule = |daily: &Value| {
        (
            200,
            json!({"machine": "this", "botId": bot, "daily": daily}),
        )
    };
    // A read also carries the machine's clock.
    let read = || {
        let (status, answer) = http(phone, "GET", &query, owner, None);
        (status, without_clock(answer))
    };
    assert_eq!(read(), rule(&Value::Null));
    let other = Some("user8@example.com");
    let denied = (
        403,
        json!({"error": "user8@example.com is not this machine's owner in Tailscale"}),
    );
    assert_eq!(http(phone, "GET", &query, other, None), denied);
    assert_eq!(
        http(phone, "POST", route, other, Some(&set(&daily))),
        denied
    );
    assert_eq!(read(), rule(&Value::Null));
    let mut invalid = set(&daily);
    invalid["runNow"] = json!(true);
    assert_eq!(
        http(phone, "POST", route, owner, Some(&invalid)),
        (
            400,
            json!({"error": "expected only machine, botId and daily"})
        )
    );
    assert_eq!(
        http(
            phone,
            "POST",
            route,
            owner,
            Some(&set(&json!({"text": "No key"})))
        ),
        (
            200,
            json!({"error": "daily must be null or contain workKey and text, and optionally time and days"})
        )
    );
    assert_eq!(
        http(phone, "GET", &format!("{route}?machine=this"), owner, None),
        (400, json!({"error": "botId is required"}))
    );
    assert_eq!(
        http(phone, "PUT", route, owner, None),
        (405, json!({"error": "that method is not served there"}))
    );
    assert_eq!(read(), rule(&Value::Null));

    assert_eq!(
        http(phone, "POST", route, owner, Some(&set(&daily))),
        rule(&daily)
    );
    assert_eq!(read(), rule(&daily));
    assert_eq!(read_rule(&relay, &bot), activation_rule(&bot, &daily));
    let scheduled = json!({"workKey": "daily", "text": "Weekend notes.",
        "time": "18:45", "days": [0, 6]});
    assert_eq!(
        http(phone, "POST", route, owner, Some(&set(&scheduled))),
        rule(&scheduled)
    );
    assert_eq!(read(), rule(&scheduled));
    assert_eq!(
        http(phone, "POST", route, owner, Some(&set(&Value::Null))),
        rule(&Value::Null)
    );
    assert_eq!(read(), rule(&Value::Null));
    assert_assignment_list(&relay, &bot, &[]);
}

#[test]
fn phone_private_bot_replies_are_owner_only_ordered_and_safe_to_retry() {
    use std::io::Write as _;
    use std::net::TcpStream;
    use std::time::Instant;

    let scratch = Scratch::new("webreplies");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    let relay = scratch.client();
    let bot = assignment_bot(&scratch, &relay);
    let other = assignment_bot(&scratch, &relay);
    let first = submitted_assignment(&relay, &assignment_submit(&bot, "first", "one", "First"));
    let second = submitted_assignment(&relay, &assignment_submit(&bot, "second", "two", "Second"));
    let id = &first["id"];
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());
    let owner = Some("me@example.com");
    let mut events = Events::open_with_login(phone, "/api/events", owner);
    while events.next_of("machines")[0]["status"] != "connected" {}

    let route = "/api/bot-assignment-replies";
    let list = |bot: &Value, id: &Value| {
        format!(
            "{route}?machine=this&botId={}&assignmentId={}",
            bot.as_str().unwrap(),
            id.as_str().unwrap()
        )
    };
    let target = list(&bot, id);
    let get = |path: &str| http(phone, "GET", path, owner, None);
    let post = |body: &Value| http(phone, "POST", route, owner, Some(body));
    let records = |id: &Value, replies: &[Value]| {
        (
            200,
            json!({"machine": "this", "botId": bot, "assignmentId": id, "replies": replies}),
        )
    };
    let first_reply =
        json!({"botId": bot, "assignmentId": id, "replyId": "r1", "text": "  First reply.\n"});
    let mut payload = first_reply.clone();
    payload["machine"] = json!("this");
    assert_eq!(get(&target), records(id, &[]));
    let non_owner = Some("user8@example.com");
    let denied = (
        403,
        json!({"error": "user8@example.com is not this machine's owner in Tailscale"}),
    );
    assert_eq!(http(phone, "GET", &target, non_owner, None), denied);
    assert_eq!(
        http(phone, "POST", route, non_owner, Some(&payload)),
        denied
    );
    let cross_site = raw(
        port,
        &format!(
            "POST /{}{route} HTTP/1.1\r\nHost: localhost:{port}\r\nTailscale-User-Login: me@example.com\r\nOrigin: https://elsewhere.invalid\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
            web.prefix,
            payload.to_string().len(),
        ),
    );
    assert!(cross_site.starts_with("HTTP/1.1 403 "), "{cross_site}");
    assert!(
        cross_site.ends_with("{\"error\":\"phone access answers only its own pages\"}"),
        "{cross_site}"
    );
    assert_eq!(
        get(&format!(
            "{route}?machine=this&botId={}",
            bot.as_str().unwrap()
        )),
        (400, json!({"error": "assignmentId is required"})),
    );
    let mut invalid = payload.clone();
    invalid["session"] = json!("not-session-input");
    assert_eq!(
        post(&invalid),
        (
            400,
            json!({"error": "expected only machine, botId, assignmentId, replyId and text"})
        )
    );
    let mut crossed = payload.clone();
    crossed["botId"] = other.clone();
    let not_found = (200, json!({"error": "private bot assignment not found"}));
    assert_eq!(post(&crossed), not_found);
    assert_eq!(get(&list(&other, id)), not_found);
    assert_eq!(get(&target), records(id, &[]));

    // Lose the HTTP answer after sending the whole request. Observe the save
    // in the read API before retrying the POST with the same id.
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(socket, "POST /{}{route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nTailscale-User-Login: me@example.com\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}", web.prefix, payload.to_string().len()).unwrap();
    socket.shutdown(std::net::Shutdown::Write).unwrap();
    drop(socket);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = get(&target);
        if result == records(id, std::slice::from_ref(&first_reply)) {
            break;
        }
        assert!(Instant::now() < deadline, "{result:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        post(&payload),
        (200, json!({"machine": "this", "reply": first_reply}))
    );
    assert_eq!(
        get(&target),
        records(id, std::slice::from_ref(&first_reply))
    );
    payload["replyId"] = json!("r2");
    payload["text"] = json!("Second reply.");
    let mut second_reply = payload.clone();
    second_reply.as_object_mut().unwrap().remove("machine");
    assert_eq!(
        post(&payload),
        (200, json!({"machine": "this", "reply": second_reply}))
    );
    let ordered = [first_reply, second_reply];
    assert_eq!(get(&target), records(id, &ordered));
    // Use a fresh observer, without the earlier role-change broadcast queued.
    let relay = scratch.client();
    assert_assignment_replies(&relay, &bot, id, &ordered);
    assert_eq!(get(&list(&bot, &second["id"])), records(&second["id"], &[]));
    assert_assignment_list(&relay, &bot, &[first, second]);
    assert_assignment_list(&relay, &other, &[]);
    assert_eq!(
        bot_request(&relay, &json!({"type": "list"})),
        json!({"type": "sessions", "sessions": []})
    );
}

/// Through `tailscale serve`, only this machine's owner in Tailscale gets
/// in; without its header, nobody unless `--web-local`; never a page that
/// names another host.
#[test]
fn phone_access_lets_in_only_the_owner_through_tailscale_serve() {
    let scratch = Scratch::new("webauth");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());

    // The API without the prefix: nothing there, even for the owner.
    let owner = Some("me@example.com");
    let (status, _) = http((port, "api"), "GET", "/browse", owner, None);
    assert_eq!(status, 404);
    let browse = "/api/browse?machine=this";
    let (status, refused) = http(phone, "GET", browse, Some("user8@example.com"), None);
    assert_eq!(status, 403);
    assert_eq!(
        refused["error"],
        "user8@example.com is not this machine's owner in Tailscale"
    );
    let (status, _) = http(phone, "GET", browse, None, None);
    assert_eq!(status, 403);
    assert_eq!(http(phone, "GET", "/", None, None).0, 403);
    let (status, folder) = http(phone, "GET", browse, Some("me@example.com"), None);
    assert_eq!((status, &folder["type"]), (200, &json!("folder")));

    // A page elsewhere renamed to loopback is not this machine.
    use std::io::{Read as _, Write as _};
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        socket,
        "GET /{}{browse} HTTP/1.1\r\nHost: evil.example:{port}\r\n\
         Tailscale-User-Login: me@example.com\r\n\r\n",
        web.prefix
    )
    .unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");

    // Named as this machine on its tailnet, as tailscale serve does: in;
    // as another machine of the tailnet: not.
    let named = |host: &str| {
        raw(
            port,
            &format!(
                "GET /{}{browse} HTTP/1.1\r\nHost: {host}\r\n\
                 Tailscale-User-Login: me@example.com\r\n\r\n",
                web.prefix
            ),
        )
    };
    let answer = named("box.tail1234.ts.net");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let answer = named("other.tail1234.ts.net");
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
}

/// A request a page of another site could send is refused before it does
/// anything: a body that isn't JSON, or another site's `Origin` or
/// `Sec-Fetch-Site`; a body is read only once the head is let in, and only
/// with a `Content-Length`.
#[test]
fn phone_access_refuses_what_a_page_elsewhere_sends_and_reads_a_body_only_once_let_in() {
    let scratch = Scratch::new("webcsrf");
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .arg("--web-local")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!(web.error, None);
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let body = json!({"machine": "this", "cwd": project}).to_string();
    let open = |headers: &str| {
        raw(
            port,
            &format!(
                "POST /{}/api/open HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}\
                 Content-Length: {}\r\n\r\n{body}",
                web.prefix,
                body.len()
            ),
        )
    };
    let started = || {
        let listed = list(&scratch, true);
        assert!(listed.status.success(), "{listed:?}");
        serde_json::from_slice::<Value>(&listed.stdout).unwrap()
    };
    let json = "Content-Type: application/json\r\n";

    // A form's text/plain, which a page elsewhere sends without asking.
    let answer = open("Content-Type: text/plain\r\n");
    assert!(answer.starts_with("HTTP/1.1 415"), "{answer}");
    let answer = open("");
    assert!(answer.starts_with("HTTP/1.1 415"), "{answer}");
    // Another site's page.
    let answer = open(&format!("{json}Origin: https://evil.example\r\n"));
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    let answer = open(&format!("{json}Sec-Fetch-Site: cross-site\r\n"));
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    assert_eq!(started(), json!([]), "no agent started");
    // A link from elsewhere still opens the app: a GET changes nothing.
    let page = raw(
        port,
        &format!(
            "GET /{}/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\n\r\n",
            web.prefix
        ),
    );
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");

    // A body sent in chunks, with no Content-Length.
    let answer = raw(
        port,
        &format!(
            "POST /{}/api/open HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{json}\
             Transfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            web.prefix,
            body.len()
        ),
    );
    assert!(answer.starts_with("HTTP/1.1 411"), "{answer}");
    // Refused from its head: its body, never sent, isn't waited for.
    let answer = raw(
        port,
        &format!(
            "POST /{}/api/open HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{json}\
             Tailscale-User-Login: you@example.com\r\nContent-Length: 1000\r\n\r\n",
            web.prefix
        ),
    );
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    assert_eq!(started(), json!([]), "no agent started");

    // Its own page.
    let answer = open(&format!("{json}Origin: http://127.0.0.1:{port}\r\n"));
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert_eq!(started().as_array().unwrap().len(), 1);
}

/// A request must arrive whole within the deadline, however slowly it
/// trickles, and only so many connections are served at once.
#[test]
fn phone_access_drops_a_request_that_trickles_and_caps_its_connections() {
    use std::io::Write as _;
    let scratch = Scratch::new("webcap");
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .arg("--web-local")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&client);
    assert_eq!(web.error, None);
    let get = format!(
        "GET /{}/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
        web.prefix
    );

    // 64 connections that say nothing hold every place: one more is closed.
    let held: Vec<std::net::TcpStream> = (0..64)
        .map(|_| std::net::TcpStream::connect(("127.0.0.1", port)).unwrap())
        .collect();
    let answer = raw(port, &get);
    assert!(!answer.starts_with("HTTP/1.1 200"), "{answer}");
    drop(held);
    let mut tries = 0;
    while !raw(port, &get).starts_with("HTTP/1.1 200") {
        tries += 1;
        assert!(tries < 100, "served again once they left");
        std::thread::sleep(Duration::from_millis(100));
    }

    // A head sent a header a second never completes in time.
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let head = format!(
        "GET /{}/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n",
        web.prefix
    );
    let _ = socket.write_all(head.as_bytes());
    for n in 0..12 {
        std::thread::sleep(Duration::from_secs(1));
        let _ = socket.write_all(format!("X-Slow: {n}\r\n").as_bytes());
    }
    let _ = socket.write_all(b"\r\n");
    let mut answer = Vec::new();
    let _ = std::io::Read::read_to_end(&mut socket, &mut answer);
    let answer = String::from_utf8_lossy(&answer);
    assert!(!answer.starts_with("HTTP/1.1 200"), "{answer}");
}

/// `gentle-shell-server phone-url` says how the phone reaches this machine
/// (the `tailscale serve` command with the secret prefix, then the address
/// to open), or why it can't; `status` only says that it serves, never the
/// prefix.
#[test]
fn phone_url_says_how_the_phone_reaches_this_machine_or_why_not() {
    let scratch = Scratch::new("phoneurl");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let phone_url = || {
        scratch
            .command("phone-url")
            .env("GENTLE_SHELL_TAILSCALE", &tailscale)
            .output()
            .unwrap()
    };
    let status = || {
        let status = scratch.command("status").output().unwrap();
        assert!(status.status.success(), "{status:?}");
        String::from_utf8_lossy(&status.stdout).into_owned()
    };
    let refused = |output: std::process::Output, why: &str| {
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(said.contains(why), "{said}");
    };

    // No server: it says so and doesn't start one.
    refused(phone_url(), "no server runs here");
    assert!(status().starts_with("not running"));

    // Switched on, but this machine isn't the host.
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    refused(
        phone_url(),
        "phone access is not serving: this machine isn't the host",
    );
    assert!(
        status().contains("\nphone access: not serving (this machine isn't the host"),
        "{}",
        status()
    );

    // The host serves it: the command with the prefix, then the address.
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    let prefix = web_of(&client).prefix;
    assert_eq!(prefix.len(), 64);
    let url = phone_url();
    assert!(url.status.success(), "{url:?}");
    assert_eq!(
        String::from_utf8_lossy(&url.stdout),
        format!(
            "Run this once on this machine:\n  \
             tailscale serve --bg http://127.0.0.1:{port}/{prefix}\n\
             Then open https://box.tail1234.ts.net/ on your phone, on the same tailnet, \
             signed in to Tailscale as this machine's owner.\n"
        )
    );
    let said = status();
    assert!(
        said.contains(
            "\nphone access: serving; `gentle-shell-server phone-url` says how to reach it\n"
        ),
        "{said}"
    );
    assert!(!said.contains(&prefix), "{said}");

    // Switched off.
    client.send(&relay::web(Some(false))).unwrap();
    web_of(&client);
    refused(phone_url(), "phone access is off");
    assert!(!status().contains("phone access"));
}

/// A stand-in `ssh` in `scratch`'s `bin` that notes each call in
/// `bin/ssh.log` and fails, with the login shell the server reads its
/// search PATH from: the `bin` folder.
fn failing_ssh(scratch: &Scratch) -> PathBuf {
    let bin = scratch.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ssh = bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexit 255\n",
            bin.join("ssh.log").display()
        ),
    )
    .unwrap();
    let shell = bin.join("login-shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nprintf '__GENTLE_PATH_START__%s__GENTLE_PATH_END__' '{}:/usr/bin:/bin'\n",
            bin.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    for script in [&ssh, &shell] {
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

/// Phone access whose port is taken says why and connects no machine;
/// once the port is free, it serves within its retry.
#[test]
fn phone_access_with_its_port_taken_says_why_and_serves_once_it_is_free() {
    let scratch = Scratch::new("webtaken");
    let bin = failing_ssh(&scratch);
    let port = free_port();
    let taken = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .arg("--web-local")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("SHELL", bin.join("login-shell"))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = scratch.client();
    let entry = json!({"name": "box", "host": "me@box", "port": 22, "fingerprint": "ssh://me@box"});
    client.send(&relay::make_host(&[entry])).unwrap();
    let web = web_of(&client);
    assert!((web.on, web.prefix.as_str()) == (true, ""), "{web:?}");
    let error = web.error.unwrap_or_default();
    assert!(
        error.contains(&format!("could not listen on 127.0.0.1 port {port}")),
        "{error}"
    );
    // Not serving, the hub connects nothing.
    client.send(&relay::web(None)).unwrap();
    assert!(web_of(&client).error.is_some());
    assert!(!bin.join("ssh.log").exists(), "the hub reached a machine");

    drop(taken);
    let prefix = loop {
        let hosting = plain::first_message(&client, Duration::from_secs(45))
            .expect("phone access tried again within its retry");
        if let Some(web) = relay::WebStatus::parse(&hosting)
            && !web.prefix.is_empty()
        {
            assert_eq!(web.error, None);
            break web.prefix;
        }
    };
    assert_eq!(http((port, &prefix), "GET", "/", None, None).0, 200);
    // Serving, its hub follows the list.
    let mut tries = 0;
    while !bin.join("ssh.log").exists() {
        tries += 1;
        assert!(tries < 100, "the hub follows the list once it serves");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Phone access serves only while this machine is the host, and says why
/// not; switched from this machine, it is kept across a restart.
#[test]
fn phone_access_is_off_while_this_machine_is_not_the_host_and_says_why() {
    let scratch = Scratch::new("webhost");
    let port = free_port();
    let start = |extra: &[String]| {
        let started = scratch.command("start").args(extra).output().unwrap();
        assert!(started.status.success(), "{started:?}");
    };
    start(&[format!("--web={port}"), "--web-local".into()]);
    let client = scratch.client();
    client.send(&relay::web(None)).unwrap();
    let off = relay::WebStatus {
        on: true,
        port,
        error: Some("this machine isn't the host: make it the host to serve phone access".into()),
        prefix: String::new(),
    };
    assert_eq!(web_of(&client), off);
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());

    client.send(&relay::make_host(&[])).unwrap();
    let prefix = web_of(&client).prefix;
    assert_eq!(http((port, &prefix), "GET", "/", None, None).0, 200);
    // The prefix without its slash moves to it, so relative URLs resolve.
    use std::io::{Read as _, Write as _};
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        socket,
        "GET /{prefix} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 308"), "{answer}");
    assert!(
        answer.contains(&format!("\r\nLocation: /{prefix}/\r\n")),
        "{answer}"
    );

    // Stepped down: off again, saying why.
    client
        .send(&relay::step_down("tailscale://vps:47471"))
        .unwrap();
    assert_eq!(web_of(&client), off);
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());

    // Switched off from this machine, kept owner-only across a restart.
    client.send(&relay::web(Some(false))).unwrap();
    assert_eq!(
        web_of(&client),
        relay::WebStatus {
            on: false,
            port,
            error: None,
            prefix: String::new()
        }
    );
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(scratch.0.join("state/web.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(scratch.command("stop").output().unwrap().status.success());
    drop(client);
    start(&["--web-local".into()]);
    let client = scratch.client();
    client.send(&relay::make_host(&[])).unwrap();
    assert!(!web_of(&client).on);
    client.send(&relay::web(Some(true))).unwrap();
    assert_eq!(web_of(&client).prefix, prefix, "kept across a restart");
    assert_eq!(http((port, &prefix), "GET", "/", None, None).0, 200);
}

/// The host follows a machine of its list over SSH as the app reaches it,
/// through a stand-in `ssh` on its PATH: its sessions, commands to them,
/// and when it goes, the last known list, never working, with when it was
/// last seen. An entry that reaches this very server is not listed twice.
#[test]
fn the_host_follows_its_machines_over_ssh_and_keeps_the_last_known_when_one_goes() {
    let other = Scratch::new("hubbox");
    let host = Scratch::new("hubhost");
    let tailscale = stand_in_tailscale(&host);
    tailnet_status(&host, json!(null));
    let bin = host.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(SERVER, bin.join("gentle-shell-server")).unwrap();
    let ssh = bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{log}'\nfor last; do :; done\n\
             case \"$*\" in\n\
               *me@legacy*)\n\
                 read -r hello || exit 1\n\
                 printf '%s\\n' '{{\"type\":\"hello\",\"version\":1}}'\n\
                 read -r list || exit 1\n\
                 printf '%s\\n' '{{\"type\":\"sessions\",\"sessions\":[]}}'\n\
                 if read -r unexpected; then echo \"unexpected relay: $unexpected\" >> '{log}'; fi\n\
                 exit 0 ;;\n\
               *me@self*) state='{host}' ;; *) state='{other}' ;; esac\n\
             export GENTLE_SHELL_SERVER_DIR=\"$state\" GENTLE_SHELL_BIN='{agent}'\n\
             exec sh -c \"$last\"\n",
            log = bin.join("ssh.log").display(),
            host = host.0.join("state").display(),
            other = other.0.join("state").display(),
            agent = other.0.join("gentle-shell").display(),
        ),
    )
    .unwrap();
    // The login shell the server reads its search PATH from.
    let shell = bin.join("login-shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nprintf '__GENTLE_PATH_START__%s__GENTLE_PATH_END__' '{}:/usr/bin:/bin'\n",
            bin.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    for script in [&ssh, &shell] {
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let box_client = other.client();
    let remote_bot = assignment_bot(&other, &box_client);
    let project = other.project().join("project");
    box_client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&box_client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    drop(box_client);

    let port = free_port();
    let mut start = host.command("start");
    start.arg(format!("--web={port}")).arg("--web-local");
    // The stand-in ssh first.
    start.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    start.env("SHELL", &shell);
    start.env("GENTLE_SHELL_TAILSCALE", &tailscale);
    let started = start.output().unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = host.client();
    let local_bot = assignment_bot(&host, &client);
    let entry = |name: &str| {
        json!({"name": name, "host": format!("me@{name}"), "port": 22,
            "fingerprint": format!("ssh://me@{name}")})
    };
    client
        .send(&relay::make_host(&[
            entry("box"),
            entry("self"),
            entry("legacy"),
        ]))
        .unwrap();
    let web = web_of(&client);
    assert_eq!(web.error, None);
    let port = (port, web.prefix.as_str());
    let mut events = Events::open(port, "/api/events");
    let machines = loop {
        let machines = events.next_of("machines");
        let ids: Vec<&Value> = machines
            .as_array()
            .unwrap()
            .iter()
            .map(|m| &m["id"])
            .collect();
        if ids
            == [
                &json!("this"),
                &json!("ssh://me@box"),
                &json!("ssh://me@legacy"),
            ]
            && machines[0]["status"] == "connected"
            && machines[1]["sessions"][0]["id"] == session.as_str()
            && machines[2]["status"] == "connected"
        {
            break machines;
        }
    };
    let found = &machines[1];
    assert_eq!(
        (
            &found["name"],
            &found["status"],
            &found["host"],
            &found["os"]
        ),
        (
            &json!("box"),
            &json!("connected"),
            &json!(false),
            &json!(std::env::consts::OS)
        )
    );

    // Identically named bots stay with their own machines, not the hub.
    let list = |machine| {
        http(
            port,
            "GET",
            &format!("/api/bots?machine={machine}"),
            None,
            None,
        )
    };
    assert_eq!(
        list("this"),
        (
            200,
            json!({"machine": "this", "bots": [{
                "id": local_bot, "name": "Notes",
                "cwd": dunce::canonicalize(host.project().join("project")).unwrap(),
                "instructions": " Summarize notes.\nKeep the links. ",
            }]})
        )
    );
    let remote = "ssh%3A%2F%2Fme%40box";
    assert_eq!(
        list(remote),
        (
            200,
            json!({"machine": "ssh://me@box", "bots": [{
                "id": remote_bot, "name": "Notes",
                "cwd": dunce::canonicalize(other.project().join("project")).unwrap(),
                "instructions": " Summarize notes.\nKeep the links. ",
            }]})
        )
    );
    assert_eq!(
        list("missing"),
        (404, json!({"error": "there is no machine \"missing\""}))
    );
    let history = |machine, bot: &Value| {
        http(
            port,
            "GET",
            &format!(
                "/api/bot-assignments?machine={machine}&botId={}",
                bot.as_str().unwrap()
            ),
            None,
            None,
        )
    };
    assert_eq!(
        history("this", &remote_bot),
        (200, json!({"error": "private bot not found"}))
    );
    let unsupported = (
        501,
        json!({"error": "private bots are not available on this connection"}),
    );
    let legacy = "ssh%3A%2F%2Fme%40legacy";
    assert_eq!(list(legacy), unsupported);
    assert_eq!(history(legacy, &local_bot), unsupported);
    assert_eq!(
        http(
            port,
            "POST",
            "/api/bot-assignments",
            None,
            Some(&json!({
                "machine": "ssh://me@legacy", "botId": local_bot, "submissionId": "old-1", "text": "Not accepted"
            }))
        ),
        unsupported
    );
    let (status, reply) = http(
        port,
        "POST",
        "/api/bot-assignments",
        None,
        Some(&json!({
            "machine": "ssh://me@box", "botId": remote_bot, "submissionId": "remote-1", "text": "Only on box"
        })),
    );
    assert_eq!(status, 200);
    assert_eq!(reply["machine"], "ssh://me@box");
    assert_eq!(reply["assignment"]["state"], "queued");
    assert_eq!(
        history(remote, &remote_bot),
        (
            200,
            json!({"machine": "ssh://me@box", "botId": remote_bot, "assignments": [reply["assignment"]],
                "runs": {reply["assignment"]["id"].as_str().unwrap():
                    {"state": "queued", "sessionId": null, "sessionAvailable": false}}})
        )
    );
    assert_eq!(
        history("this", &local_bot),
        (
            200,
            json!({"machine": "this", "botId": local_bot, "assignments": [], "runs": {}})
        )
    );

    let route = "/api/bot-assignment-replies";
    let assignment = &reply["assignment"]["id"];
    let remote_query = format!(
        "{route}?machine={remote}&botId={}&assignmentId={}",
        remote_bot.as_str().unwrap(),
        assignment.as_str().unwrap()
    );
    let mut payload = json!({"machine": "ssh://me@box", "botId": remote_bot,
        "assignmentId": assignment, "replyId": "phone-reply", "text": "Stays on box"});
    let reply_record = json!({"botId": remote_bot, "assignmentId": assignment,
        "replyId": "phone-reply", "text": "Stays on box"});
    let post = |body: &Value| http(port, "POST", route, None, Some(body));
    assert_eq!(
        post(&payload),
        (
            200,
            json!({"machine": "ssh://me@box", "reply": reply_record})
        )
    );
    assert_eq!(
        http(port, "GET", &remote_query, None, None),
        (
            200,
            json!({"machine": "ssh://me@box",
        "botId": remote_bot, "assignmentId": assignment, "replies": [reply_record]})
        )
    );
    let owner_relay = other.client();
    assert_assignment_replies(&owner_relay, &remote_bot, assignment, &[reply_record]);
    assert_assignment_list(
        &owner_relay,
        &remote_bot,
        std::slice::from_ref(&reply["assignment"]),
    );
    drop(owner_relay);
    payload["machine"] = json!("this");
    assert_eq!(
        post(&payload),
        (200, json!({"error": "private bot not found"}))
    );
    assert_eq!(
        http(
            port,
            "GET",
            &remote_query.replace(remote, "this"),
            None,
            None
        ),
        (200, json!({"error": "private bot not found"}))
    );
    payload["machine"] = json!("ssh://me@legacy");
    let unsupported_replies = (
        501,
        json!({"error": "private bot replies are not available on this connection"}),
    );
    assert_eq!(post(&payload), unsupported_replies);
    assert_eq!(
        http(
            port,
            "GET",
            &remote_query.replace(remote, legacy),
            None,
            None
        ),
        unsupported_replies
    );

    let route = "/api/bot-assignment-run";
    let query = format!(
        "{route}?machine={{machine}}&botId={}&assignmentId={}",
        remote_bot.as_str().unwrap(),
        assignment.as_str().unwrap()
    );
    let run_status = |machine| {
        http(
            port,
            "GET",
            &query.replace("{machine}", machine),
            None,
            None,
        )
    };
    let run_start = |machine| {
        http(
            port,
            "POST",
            route,
            None,
            Some(&json!({
                "machine": machine, "botId": remote_bot, "assignmentId": assignment
            })),
        )
    };
    let unsupported_runs = (
        501,
        json!({"error": "private bot runs are not available on this connection"}),
    );
    assert_eq!(run_status(legacy), unsupported_runs);
    assert_eq!(run_start("ssh://me@legacy"), unsupported_runs);
    let unsupported_daily = (
        501,
        json!({"error": "private bot activations are not available on this connection"}),
    );
    let daily_query = format!(
        "/api/bot-daily?machine={legacy}&botId={}",
        remote_bot.as_str().unwrap()
    );
    assert_eq!(
        http(port, "GET", &daily_query, None, None),
        unsupported_daily
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/bot-delete",
            None,
            Some(&json!({"machine": "ssh://me@legacy", "botId": remote_bot}))
        ),
        (
            501,
            json!({"error": "private bot deletion is not available on this connection"})
        )
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/bot-daily",
            None,
            Some(&json!({"machine": "ssh://me@legacy", "botId": remote_bot, "daily": null}))
        ),
        unsupported_daily
    );
    assert_eq!(
        {
            let (status, answer) = http(
                port,
                "GET",
                &daily_query.replace(legacy, remote),
                None,
                None,
            );
            (status, without_clock(answer))
        },
        (
            200,
            json!({"machine": "ssh://me@box", "botId": remote_bot, "daily": null})
        )
    );
    let wrong_machine = (200, json!({"error": "private bot not found"}));
    assert_eq!(run_status("this"), wrong_machine);
    assert_eq!(run_start("this"), wrong_machine);
    let remote_run = |state, reason: Option<&Value>| {
        let mut run = json!({"machine": "ssh://me@box", "botId": remote_bot,
            "assignmentId": assignment, "state": state, "sessionId": null, "sessionAvailable": false});
        if let Some(reason) = reason {
            run["reason"] = reason.clone();
        }
        (200, run)
    };
    assert_eq!(run_status(remote), remote_run("queued", None));
    let reason =
        json!("the bot session did not report a conversation in this account's sessions folder");
    assert_eq!(run_start("ssh://me@box"), (200, json!({"error": reason})));
    // The ordinary launch reserved a session before its stand-in was refused.
    let (status, mut refused) = run_status(remote);
    assert!(refused["sessionId"].is_string(), "{refused}");
    refused["sessionId"] = Value::Null;
    assert_eq!((status, refused), remote_run("notDelivered", Some(&reason)));
    assert_eq!(
        history(remote, &remote_bot).1["assignments"],
        json!([reply["assignment"]])
    );
    assert!(!other.0.join("project/bot-launches").exists());

    // Driven through the host.
    let body = json!({"machine": "ssh://me@box", "session": session,
        "command": {"type": "run"}});
    let (status, response) = http(port, "POST", "/api/command", None, Some(&body));
    assert_eq!((status, &response["success"]), (200, &json!(true)));
    loop {
        let machines = events.next_of("machines");
        if machines[1]["sessions"][0]["state"] == "working" {
            break;
        }
    }

    // It goes: what it listed stays, none of it working.
    assert!(other.command("stop").output().unwrap().status.success());
    let gone = loop {
        let machines = events.next_of("machines");
        if machines[1]["status"] == "unreachable" {
            break machines[1].clone();
        }
    };
    assert!(gone["lastSeen"].is_u64(), "{gone}");
    assert_eq!(gone["sessions"][0]["id"], session.as_str());
    assert_eq!(gone["sessions"][0]["state"], "idle");

    // Tried again: its server comes back with the session restored.
    loop {
        let machines = events.next_of("machines");
        if machines[1]["status"] == "connected" && machines[1]["sessions"][0]["restored"] == true {
            break;
        }
    }
    drop(events);
    // Phone access off: the hub stops and lets go of its connection, with
    // no retry left waiting, so a machine stopped stays stopped.
    client.send(&relay::web(Some(false))).unwrap();
    assert!(!web_of(&client).on);
    let calls = || std::fs::read_to_string(bin.join("ssh.log")).unwrap();
    let before = calls();
    assert!(!before.contains("unexpected relay:"), "{before}");
    assert!(other.command("stop").output().unwrap().status.success());
    let status = other.command("status").output().unwrap();
    assert!(String::from_utf8_lossy(&status.stdout).starts_with("not running"));
    assert_eq!(calls(), before, "the hub reached the machine again");
}

/// A session is listed by what it is about, not its folder: its first
/// prompt's first line until the agent names it, then that name, which a
/// later prompt never replaces.
#[test]
fn a_listed_session_takes_its_first_prompt_then_its_name() {
    let scratch = Scratch::new("title");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    assert_eq!(next(&client, "sessions")["sessions"][0]["title"], "project");
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    // The list goes out again when the title changes.
    let titled = |command: &str, expected: &str| {
        client
            .send(&relay::request(&session, command, json!({"type": command})))
            .unwrap();
        while next(&client, "sessions")["sessions"][0]["title"] != expected {}
    };
    titled("say", "Fix the titles");
    titled("name", "Auth fixes");
    client
        .send(&relay::request(&session, "say2", json!({"type": "say"})))
        .unwrap();
    next(&client, "response");
    // A later client sees the name, and a new prompt did not replace it.
    let later = scratch.client();
    later.send(&json!({"type": "list"})).unwrap();
    assert_eq!(
        next(&later, "sessions")["sessions"][0]["title"],
        "Auth fixes"
    );
}

fn bot_delete_request(bot: &Value) -> Value {
    json!({"type": "bot_delete", "id": "delete", "botId": bot})
}

fn bot_deleted(bot: &Value) -> Value {
    json!({"type": "bot_deleted", "id": "delete", "botId": bot})
}

fn bot_error(message: &str) -> Value {
    json!({"type": "error", "id": "delete", "message": message})
}

/// The files of the server's state folder that belong to `bot`.
fn bot_files(scratch: &Scratch, bot: &Value) -> Vec<String> {
    let prefix = format!("bot-{}-", bot.as_str().unwrap());
    let mut names: Vec<String> = std::fs::read_dir(scratch.0.join("state"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(&prefix))
        .collect();
    names.sort();
    names
}

fn listed_bots(client: &Connection) -> Vec<Value> {
    run_request(client, &relay::bot_list("list"))["bots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bot| bot["id"].clone())
        .collect()
}

#[test]
fn private_bot_delete_removes_the_bot_and_its_records_but_never_its_conversations() {
    let scratch = Scratch::new("bot-del");
    bot_launcher(&scratch);
    let (client, hello) = scratch.client_greeted();
    assert_eq!(hello["botDelete"], true);
    let bot = assignment_bot(&scratch, &client);
    let other_request = bot_create(&scratch, "create-other");
    let other = created_bot(&run_request(&client, &other_request), &other_request)["id"].clone();
    let started = submitted_assignment(&client, &assignment_submit(&bot, "s1", "one", "work"));
    let queued = submitted_assignment(&client, &assignment_submit(&bot, "s2", "two", "later"));
    let kept = submitted_assignment(&client, &assignment_submit(&other, "s3", "three", "mine"));
    let reply = assignment_reply_append(&bot, &started["id"], "r1", "an answer");
    assert_eq!(
        run_request(&client, &reply)["type"],
        "bot_assignment_reply_appended"
    );
    let daily = json!({"workKey": "notes", "text": "Review the daily notes."});
    run_request(&client, &activation_daily(&bot, daily.clone()));
    run_request(&client, &activation_daily(&other, daily.clone()));
    let start = bot_run("bot_assignment_start", &bot, &started);
    let run = run_request(&client, &start);
    let session = run["sessionId"].clone();
    assert_eq!(run["state"], "delivered", "{run}");
    let conversation = scratch
        .0
        .join("account/agent/sessions/--project--/test.jsonl");
    assert!(conversation.is_file());
    assert_eq!(
        bot_files(&scratch, &bot).len(),
        4,
        "{:?}",
        bot_files(&scratch, &bot)
    );
    let others_files = bot_files(&scratch, &other);

    assert_eq!(
        run_request(&client, &bot_delete_request(&bot)),
        bot_deleted(&bot)
    );
    assert_eq!(bot_files(&scratch, &bot), Vec::<String>::new());
    assert_eq!(bot_files(&scratch, &other), others_files);
    assert!(conversation.is_file(), "its conversation is kept");
    assert_eq!(listed_bots(&client), vec![other.clone()]);
    assert_assignment_list(&client, &other, std::slice::from_ref(&kept));
    for request in [
        assignment_list(&bot),
        bot_run("bot_assignment_status", &bot, &queued),
        start.clone(),
        activation_read(&bot),
        assignment_submit(&bot, "s4", "four", "again"),
    ] {
        let reply = run_request(&client, &request);
        assert_eq!(reply["message"], "private bot not found", "{request}");
    }
    assert_eq!(
        run_request(&client, &bot_delete_request(&bot)),
        bot_error("private bot not found")
    );
    // Its session was never the bot's to stop: it is an ordinary session.
    client.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&client, "sessions")["sessions"][0]["id"], session);
    client
        .send(&relay::attach(session.as_str().unwrap()))
        .unwrap();
    assert_eq!(
        next(&client, "snapshot")["messages"][0]["content"],
        "normal snapshot"
    );

    let (client, _) = restart_activation_server(&scratch, client);
    assert_eq!(listed_bots(&client), vec![other.clone()]);
    assert_eq!(bot_files(&scratch, &bot), Vec::<String>::new());
    client.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&client, "sessions")["sessions"][0]["id"], session);
    assert!(conversation.is_file());
}

#[test]
fn private_bot_delete_refuses_while_delivery_is_unconfirmed_and_removes_nothing() {
    let scratch = Scratch::new("bot-del-open");
    bot_launcher(&scratch);
    std::fs::write(scratch.0.join("project/lost-ack"), "").unwrap();
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let assignment =
        submitted_assignment(&client, &assignment_submit(&bot, "s1", "one", "one turn"));
    let uncertain = run_request(&client, &bot_run("bot_assignment_start", &bot, &assignment));
    assert_eq!(uncertain["state"], "unconfirmed", "{uncertain}");
    let files = bot_files(&scratch, &bot);
    assert_eq!(
        run_request(&client, &bot_delete_request(&bot)),
        bot_error(
            "a private bot assignment's delivery is unconfirmed; check its session before deleting the bot"
        )
    );
    assert_eq!(bot_files(&scratch, &bot), files);
    assert_eq!(listed_bots(&client), vec![bot.clone()]);
    assert_assignment_list(&client, &bot, &[assignment]);
}

#[test]
fn private_bot_delete_leaves_no_pending_schedule_or_event_behind() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let scratch = Scratch::new("bot-del-day");
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let daily = json!({"workKey": "notes", "text": "Review the daily notes."});
    run_request(&client, &activation_daily(&bot, daily));
    let checkpoint = scratch
        .0
        .join("state")
        .join(format!("bot-{}-daily.json", bot.as_str().unwrap()));
    let rule = std::fs::read_to_string(&checkpoint).unwrap();
    assert_eq!(
        run_request(&client, &bot_delete_request(&bot)),
        bot_deleted(&bot)
    );
    let event = run_request(&client, &activation_event(&bot, "notes", "utc-1", "late"));
    assert_eq!(event["message"], "private bot not found");
    // Even a rule left behind by an interrupted cleanup, with days due,
    // queues nothing for a bot that is gone.
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400;
    let mut record: Value = serde_json::from_str(&rule).unwrap();
    record["nextDay"] = json!(today - 2);
    std::fs::write(&checkpoint, record.to_string()).unwrap();
    let (client, _) = restart_activation_server(&scratch, client);
    assert_eq!(listed_bots(&client), Vec::<Value>::new());
    assert_eq!(
        bot_files(&scratch, &bot),
        [checkpoint.file_name().unwrap().to_str().unwrap()]
    );
}

#[test]
fn phone_private_bot_delete_is_owner_only_and_forwards_to_the_relay() {
    let scratch = Scratch::new("webdel");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let relay = scratch.client();
    let bot = assignment_bot(&scratch, &relay);
    let other_request = bot_create(&scratch, "create-other");
    let other = created_bot(&run_request(&relay, &other_request), &other_request)["id"].clone();
    relay.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&relay);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());
    let owner = Some("me@example.com");
    let mut events = Events::open_with_login(phone, "/api/events", owner);
    while events.next_of("machines")[0]["status"] != "connected" {}

    let route = "/api/bot-delete";
    let delete = |bot: &Value| json!({"machine": "this", "botId": bot});
    let denied = (
        403,
        json!({"error": "user8@example.com is not this machine's owner in Tailscale"}),
    );
    let other_login = Some("user8@example.com");
    assert_eq!(
        http(phone, "POST", route, other_login, Some(&delete(&bot))),
        denied
    );
    assert_eq!(listed_bots(&relay), [bot.clone(), other.clone()]);
    let mut invalid = delete(&bot);
    invalid["force"] = json!(true);
    assert_eq!(
        http(phone, "POST", route, owner, Some(&invalid)),
        (400, json!({"error": "expected only machine and botId"}))
    );
    assert_eq!(
        http(phone, "GET", route, owner, None),
        (405, json!({"error": "that method is not served there"}))
    );
    assert_eq!(listed_bots(&relay), [bot.clone(), other.clone()]);
    assert_eq!(
        http(phone, "POST", route, owner, Some(&delete(&bot))),
        (
            200,
            json!({"machine": "this", "botId": bot, "deleted": true})
        )
    );
    assert_eq!(listed_bots(&relay), vec![other.clone()]);
    assert_eq!(
        http(phone, "POST", route, owner, Some(&delete(&bot))),
        (200, json!({"error": "private bot not found"}))
    );
    assert_eq!(listed_bots(&relay), [other]);
}

/// The folder the server keeps its state in.
fn state_dir(scratch: &Scratch) -> PathBuf {
    scratch.0.join("state")
}

/// What the server started each of its agents with, oldest first: the
/// stand-in records its arguments there.
fn agents_started(scratch: &Scratch) -> Vec<String> {
    std::fs::read_to_string(state_dir(scratch).join("agents.args"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// The pid of each agent the server started, oldest first.
fn agent_pids(scratch: &Scratch) -> Vec<String> {
    std::fs::read_to_string(state_dir(scratch).join("agents.pids"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// How many of the agents the server started still run.
fn running_agents(scratch: &Scratch) -> usize {
    agent_pids(scratch)
        .iter()
        .filter(|pid| running(pid))
        .count()
}

/// Session `id` as the list last said it, once `holds`.
fn entry_where(connection: &Connection, id: &str, holds: impl Fn(&Value) -> bool) -> Value {
    loop {
        let listed = next(connection, "sessions");
        let entry = listed["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["id"] == id)
            .cloned();
        if let Some(entry) = entry
            && holds(&entry)
        {
            return entry;
        }
    }
}

/// The sessions the server saved, as text.
fn saved_sessions(scratch: &Scratch) -> String {
    std::fs::read_to_string(state_dir(scratch).join("sessions.json")).unwrap_or_default()
}

/// Wait for its conversation file to be saved before it goes to sleep.
fn waiting_for_its_file(scratch: &Scratch) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !saved_sessions(scratch).contains("conversation.jsonl") {
        assert!(
            std::time::Instant::now() < deadline,
            "its conversation file was not saved: {}",
            saved_sessions(scratch)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The `error` the server refuses `message` with.
fn refused(connection: &Connection, message: &Value) -> Value {
    connection.send(message).unwrap();
    next(connection, "error")
}

/// Send `command` as `id` and wait until its answer came and the list says
/// `state`, in whichever order the server sends them.
fn sent(connection: &Connection, session: &str, id: &str, command: Value, state: &str) {
    connection
        .send(&relay::request(session, id, command))
        .unwrap();
    let (mut answered, mut listed) = (false, false);
    while !(answered && listed) {
        let message =
            plain::first_message(connection, Duration::from_secs(10)).expect("no answer came");
        match message["type"].as_str() {
            Some("response") if message["id"] == id => answered = true,
            Some("sessions") if message["sessions"][0]["state"] == state => listed = true,
            _ => {}
        }
    }
}

/// Wait out the server's quiet period: an explicit `hibernate` is refused
/// while a client message or an activity change is that recent (the `QUIET`
/// of `host.rs`), so a test that means to sleep a session which just did
/// something waits first.
fn quiet() {
    std::thread::sleep(Duration::from_millis(2_500));
}

/// Put `session` to sleep and wait for the list to say so; why it was
/// refused, when it was.
fn hibernated(connection: &Connection, session: &str) -> Value {
    connection.send(&relay::hibernate(session)).unwrap();
    loop {
        let message =
            plain::first_message(connection, Duration::from_secs(10)).expect("no answer came");
        match message["type"].as_str() {
            Some("error") => panic!("hibernation was refused: {}", message["message"]),
            Some("sessions") if message["sessions"][0]["hibernated"] == true => {
                return message["sessions"][0].clone();
            }
            _ => {}
        }
    }
}

#[test]
fn hibernating_stops_the_agent_keeps_the_session_listed_and_a_prompt_wakes_it() {
    let scratch = Scratch::new("hib");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let conversation = project.join("conversation.jsonl");
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    client
        .send(&relay::request(
            &session,
            "p1",
            json!({"type": "prompt", "message": "hi"}),
        ))
        .unwrap();
    next(&client, "response");
    waiting_for_its_file(&scratch);
    let pid = agent_pids(&scratch).first().cloned().unwrap();
    assert!(running(&pid), "{pid} does not run");

    // Still listed, asleep, with its agent (and whatever it started) gone.
    quiet();
    let entry = hibernated(&client, &session);
    assert_eq!(entry["id"], session.as_str());
    assert_eq!(entry["title"], "project");
    assert_eq!(entry["state"], "idle");
    assert!(gone(&pid), "the agent still runs");

    // The client attached when it went to sleep is not detached: a prompt
    // wakes it, resuming its own conversation, and the answer comes back.
    client
        .send(&relay::request(
            &session,
            "p2",
            json!({"type": "prompt", "message": "again"}),
        ))
        .unwrap();
    assert_eq!(next(&client, "response")["id"], "p2");
    let started = agents_started(&scratch);
    assert_eq!(started.len(), 2, "{started:?}");
    assert_eq!(
        started[1],
        format!("--mode rpc --session {}", conversation.display())
    );
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0].get("hibernated"), None, "{listed}");
    assert_eq!(listed["sessions"][0]["state"], "idle");
}

fn client_with_production_idle_floor(scratch: &Scratch) -> Connection {
    let mut command = scratch.command("stdio");
    command.env_remove("GENTLE_SHELL_SERVER_TEST_IDLE_FLOOR_SECS");
    Scratch::greet(command).0
}

fn idle_timeout(client: &Connection, seconds: Option<u64>) -> Value {
    run_request(client, &relay::idle_timeout("timeout", seconds))
}

fn assert_idle_timeout(client: &Connection, set: Option<u64>, expected: u64) {
    assert_eq!(
        idle_timeout(client, set),
        json!({"type": "idle_timeout", "id": "timeout", "seconds": expected})
    );
}

fn open_for_sweep(client: &Connection, cwd: &Path) -> String {
    let opened = run_request(client, &relay::open("open", cwd.to_str().unwrap()));
    assert_eq!(opened["type"], "opened", "{opened}");
    opened["session"].as_str().unwrap().to_owned()
}

fn attach_for_sweep(client: &Connection, session: &str) -> Value {
    client.send(&relay::attach(session)).unwrap();
    let snapshot = next(client, "snapshot");
    assert_eq!(snapshot["session"], session);
    snapshot
}

fn awake_for_sweep(client: &Connection, session: &str, activity: &str) -> Value {
    client.send(&json!({"type": "list"})).unwrap();
    let entry = entry_where(client, session, |entry| entry["state"] == activity);
    assert_eq!(entry.get("hibernated"), None, "{entry}");
    entry
}

#[test]
fn idle_sweep_setting_defaults_to_thirty_minutes_and_zero_stays_off_after_restart() {
    let scratch = Scratch::new("ist");
    let client = client_with_production_idle_floor(&scratch);
    assert_idle_timeout(&client, None, 1800);
    assert_idle_timeout(&client, Some(0), 0);
    for seconds in [json!(-1), json!("0"), Value::Null] {
        assert_eq!(
            run_request(
                &client,
                &json!({"type": "idle_timeout", "id": "invalid", "seconds": seconds})
            ),
            json!({"type": "error", "id": "invalid", "message": "seconds must be a non-negative integer"})
        );
        assert_idle_timeout(&client, None, 0);
    }
    stop_server(&scratch, client);
    let client = client_with_production_idle_floor(&scratch);
    assert_idle_timeout(&client, None, 0);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_leaves_an_agent_awake_until_the_timeout_is_enabled() {
    let scratch = Scratch::new("ison");
    let (client, hello) = scratch.client_greeted();
    assert!(relay::supports_idle_timeout(&hello));
    assert_idle_timeout(&client, Some(0), 0);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    let snapshot = attach_for_sweep(&client, &session);
    assert_eq!(snapshot["messages"][0]["content"], "hello");
    quiet();
    let reply = run_request(
        &client,
        &relay::request(&session, "state", json!({"type": "get_state"})),
    );
    assert_eq!(reply["record"]["success"], true);
    awake_for_sweep(&client, &session, "idle");
    assert_eq!(agents_started(&scratch), ["--mode rpc"]);
    assert_eq!(running_agents(&scratch), 1);
    // The same old idle session becomes eligible once the setting is on.
    assert_idle_timeout(&client, Some(1), 1);
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_stops_a_headless_agent_and_keeps_its_conversation() {
    let scratch = Scratch::new("ish");
    let project = std::fs::canonicalize(scratch.0.join("project")).unwrap();
    let client = scratch.client();
    assert_idle_timeout(&client, Some(1), 1);
    let session = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &session);
    let command = relay::request(
        &session,
        "first",
        json!({"type": "prompt", "message": "hi"}),
    );
    assert_eq!(run_request(&client, &command)["record"]["success"], true);
    let pid = agent_pids(&scratch).remove(0);
    drop(client);
    assert!(gone(&pid), "the idle headless agent still runs");

    let client = scratch.client();
    client.send(&json!({"type": "list"})).unwrap();
    let entry = entry_where(&client, &session, |entry| entry["hibernated"] == true);
    assert_eq!(entry["cwd"], project.to_str().unwrap());
    assert_eq!(entry["state"], "idle");
    assert_eq!(
        attach_for_sweep(&client, &session)["messages"][0]["content"],
        format!("resumed {}", project.join("conversation.jsonl").display())
    );
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_retains_an_attachment_and_a_prompt_resumes_the_conversation() {
    let scratch = Scratch::new("isa");
    let project = std::fs::canonicalize(scratch.0.join("project")).unwrap();
    let client = scratch.client();
    assert_idle_timeout(&client, Some(1), 1);
    let session = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &session);
    let pid = agent_pids(&scratch).remove(0);
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
    let reply = run_request(
        &client,
        &relay::request(
            &session,
            "wake",
            json!({"type": "prompt", "message": "again"}),
        ),
    );
    assert_eq!(reply["type"], "response", "{reply}");
    assert_eq!(reply["record"]["success"], true);
    awake_for_sweep(&client, &session, "idle");
    assert!(gone(&pid), "the old agent still runs");
    assert_eq!(
        agents_started(&scratch),
        [
            "--mode rpc".to_owned(),
            format!(
                "--mode rpc --session {}",
                project.join("conversation.jsonl").display()
            )
        ]
    );
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_skips_a_timed_out_agent_on_the_next_pass() {
    let scratch = Scratch::new("isretry");
    let client = scratch.client();
    let stalled = scratch.0.join("project");
    let stalled_session = open_for_sweep(&client, &stalled);
    waiting_for_its_file(&scratch);
    std::fs::write(stalled.join("stall-state"), "").unwrap();
    let probes = stalled.join("state-probes");
    assert_idle_timeout(&client, Some(1), 1);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !probes.exists() {
        assert!(std::time::Instant::now() < deadline, "no probe started");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Open a healthy session during the first probe's wait. It can only
    // sleep on a later pass, and should not have to wait for another probe.
    let healthy = scratch.0.join("healthy");
    std::fs::create_dir(&healthy).unwrap();
    std::fs::write(healthy.join("log-sleep"), "").unwrap();
    let healthy_session = open_for_sweep(&client, &healthy);
    entry_where(&client, &healthy_session, |entry| {
        entry["hibernated"] == true
    });
    assert!(gone(agent_pids(&scratch).last().unwrap()));
    let order = std::fs::read_to_string(probes).unwrap();
    assert!(order.starts_with("probe\nhealthy\n"), "{order}");
    awake_for_sweep(&client, &stalled_session, "idle");
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_is_not_postponed_by_relay_or_agent_reads() {
    let scratch = Scratch::new("isp");
    let client = scratch.client();
    assert_idle_timeout(&client, Some(1), 1);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    let first = awake_for_sweep(&client, &session, "idle");
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let (send, received) = std::sync::mpsc::channel();
    let incoming = client.incoming().clone();
    let reader = std::thread::spawn(move || {
        while let Ok(message) = incoming.recv_blocking() {
            if send.send(message).is_err() {
                break;
            }
        }
    });
    loop {
        for (id, command) in [("state", "get_state"), ("messages", "get_messages")] {
            client
                .send(&relay::request(&session, id, json!({"type": command})))
                .unwrap();
        }
        client
            .send(&relay::desktop(
                &session,
                "desktop",
                &json!({
                    "requestId": "read", "method": "get_snapshot", "params": {}
                })
                .to_string(),
            ))
            .unwrap();
        client.send(&json!({"type": "list"})).unwrap();
        let next_poll = std::time::Instant::now() + Duration::from_millis(150);
        while let Ok(message) =
            received.recv_timeout(next_poll.saturating_duration_since(std::time::Instant::now()))
        {
            if message["type"] != "sessions" {
                continue;
            }
            let entry = &message["sessions"][0];
            if entry["hibernated"] == true {
                // A poll can already be in flight and wake it. The ordered
                // asleep announcement proves it was idle long enough.
                drop(received);
                drop(client);
                reader.join().unwrap();
                return;
            }
            assert_eq!(entry["since"], first["since"], "a read counted as activity");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "polling kept the session awake"
        );
    }
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_wakes_a_never_used_session_fresh_in_the_same_folder() {
    let scratch = Scratch::new("isf");
    let project = std::fs::canonicalize(scratch.0.join("project")).unwrap();
    std::fs::write(project.join("no-file"), "").unwrap();
    let client = scratch.client();
    assert_idle_timeout(&client, Some(1), 1);
    let session = open_for_sweep(&client, &project);
    assert_eq!(
        attach_for_sweep(&client, &session)["state"],
        json!({"isStreaming": false})
    );
    let entry = entry_where(&client, &session, |entry| entry["hibernated"] == true);
    assert_eq!(entry["cwd"], project.to_str().unwrap());
    let reply = run_request(
        &client,
        &relay::request(&session, "show", json!({"type": "get_state"})),
    );
    assert_eq!(reply["record"]["data"], json!({"isStreaming": false}));
    awake_for_sweep(&client, &session, "idle");
    assert_eq!(agents_started(&scratch), ["--mode rpc", "--mode rpc"]);
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_does_not_stop_a_recent_prompt_or_one_with_a_slow_ack() {
    let scratch = Scratch::new("iss");
    let client = scratch.client();
    assert_idle_timeout(&client, Some(2), 2);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    let before = awake_for_sweep(&client, &session, "idle")["since"]
        .as_u64()
        .unwrap();
    let sent_at = std::time::Instant::now();
    let reply = run_request(
        &client,
        &relay::request(
            &session,
            "prompt",
            json!({"type": "prompt", "message": "slow-turn"}),
        ),
    );
    assert_eq!(reply["record"]["success"], true);
    assert!(sent_at.elapsed() > Duration::from_secs(2));
    let entry = awake_for_sweep(&client, &session, "idle");
    assert!(
        entry["since"].as_u64().unwrap() >= before + 2_000,
        "{entry}"
    );
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session is running a turn");
    entry_where(&client, &session, |entry| entry["state"] == "working");
    assert_eq!(agents_started(&scratch), ["--mode rpc"]);
    sent(
        &client,
        &session,
        "settle",
        json!({"type": "settle"}),
        "idle",
    );
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_keeps_a_slow_prompt_after_its_sender_disconnects() {
    let scratch = Scratch::new("isdrop");
    let sender = scratch.client();
    let observer = scratch.client();
    assert_idle_timeout(&observer, Some(1), 1);
    let session = open_for_sweep(&sender, &scratch.0.join("project"));
    attach_for_sweep(&sender, &session);
    sender
        .send(&relay::request(
            &session,
            "prompt",
            json!({"type": "prompt", "message": "slow-turn"}),
        ))
        .unwrap();
    let barrier = relay::request(&session, "barrier", json!({"type": "get_state"}));
    assert_eq!(run_request(&sender, &barrier)["record"]["success"], true);
    let pid = agent_pids(&scratch).remove(0);
    drop(sender);
    observer.send(&json!({"type": "list"})).unwrap();
    let entry = entry_where(&observer, &session, |entry| {
        entry["hibernated"] == true || entry["state"] == "working"
    });
    assert_eq!(entry["state"], "working", "{entry}");
    assert!(running(&pid));
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_keeps_an_acked_prompt_until_its_turn_finishes() {
    let scratch = Scratch::new("isheld");
    let mut command = scratch.command("stdio");
    // Keep an effective floor above QUIET, but short enough to watch the
    // session sweep after the turn really finishes.
    command.env("GENTLE_SHELL_SERVER_TEST_IDLE_FLOOR_SECS", "5");
    let client = Scratch::greet(command).0;
    assert_idle_timeout(&client, Some(1), 1);
    let project = scratch.0.join("project");
    let session = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &session);
    let prompt = relay::request(
        &session,
        "prompt",
        json!({"type": "prompt", "message": "held-turn"}),
    );
    assert_eq!(run_request(&client, &prompt)["record"]["success"], true);
    let pid = agent_pids(&scratch).remove(0);
    quiet();
    awake_for_sweep(&client, &session, "idle");
    assert!(running(&pid));
    let run = relay::request(&session, "start", json!({"type": "run"}));
    assert_eq!(run_request(&client, &run)["record"]["success"], true);
    awake_for_sweep(&client, &session, "working");
    let end = relay::request(&session, "end", json!({"type": "settle"}));
    assert_eq!(run_request(&client, &end)["record"]["success"], true);
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
    assert!(gone(&pid));
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_keeps_a_bot_assignment_after_its_ack_deadline() {
    let scratch = Scratch::new("islatebot");
    bot_launcher(&scratch);
    let project = scratch.0.join("project");
    std::fs::write(project.join("slow-assignment"), "").unwrap();
    let client = scratch.client();
    assert_idle_timeout(&client, Some(1), 1);
    let bot = assignment_bot(&scratch, &client);
    let assignment = submitted_assignment(
        &client,
        &assignment_submit(&bot, "sub", "one", "keep working"),
    );
    let run = run_request(&client, &bot_run("bot_assignment_start", &bot, &assignment));
    assert_eq!(run["state"], "unconfirmed", "{run}");
    let session = run["sessionId"].as_str().unwrap();
    let pids = std::fs::read_to_string(project.join("bot-pids")).unwrap();
    let pid = pids.lines().next().unwrap();
    client.send(&json!({"type": "list"})).unwrap();
    let entry = entry_where(&client, session, |entry| {
        entry["hibernated"] == true || entry["state"] == "working"
    });
    assert_eq!(entry["state"], "working", "{entry}");
    assert!(running(pid));
    let status = run_request(
        &client,
        &bot_run("bot_assignment_status", &bot, &assignment),
    );
    assert_eq!(status["state"], "unconfirmed", "{status}");
    assert_eq!(status["sessionId"], session);
}

fn assert_work_refuses_hibernation(client: &Connection, session: &str) {
    client.send(&relay::hibernate(session)).unwrap();
    loop {
        let reply = plain::first_message(client, Duration::from_secs(10)).unwrap();
        if reply["type"] == "error" {
            assert_eq!(reply["message"], "that session is running a turn");
            assert_eq!(reply["session"], session);
            break;
        }
        if reply["type"] == "sessions" {
            assert_ne!(reply["sessions"][0]["hibernated"], true, "{reply}");
        }
    }
}

#[test]
fn a_model_change_keeps_its_quiet_window_even_with_the_sweep_disabled() {
    let scratch = Scratch::new("ism");
    let client = scratch.client();
    assert_idle_timeout(&client, Some(0), 0);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    let change = relay::request(
        &session,
        "model",
        json!({"type": "set_model", "provider": "mock", "modelId": "mock-1"}),
    );
    assert_eq!(run_request(&client, &change)["record"]["success"], true);
    assert_work_refuses_hibernation(&client, &session);
    quiet();
    hibernated(&client, &session);
}

#[test]
fn an_unknown_desktop_method_counts_as_activity_but_a_known_read_does_not() {
    let scratch = Scratch::new("isdesk");
    let client = scratch.client();
    assert_idle_timeout(&client, Some(0), 0);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    let request = |method| {
        relay::desktop(
            &session,
            method,
            &json!({"requestId": method, "method": method}).to_string(),
        )
    };
    assert_eq!(
        run_request(&client, &request("future_method"))["record"]["success"],
        true
    );
    assert_work_refuses_hibernation(&client, &session);
    quiet();
    assert_eq!(
        run_request(&client, &request("get_config"))["record"]["success"],
        true
    );
    hibernated(&client, &session);
}

#[test]
fn out_of_order_preflight_does_not_leave_a_finished_turn_busy() {
    let scratch = Scratch::new("order");
    let client = scratch.client();
    assert_idle_timeout(&client, Some(0), 0);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    client
        .send(&relay::request(
            &session,
            "a",
            json!({"type": "prompt", "message": "park-older"}),
        ))
        .unwrap();
    let newer = relay::request(
        &session,
        "b",
        json!({"type": "prompt", "message": "fast-newer"}),
    );
    assert_eq!(run_request(&client, &newer)["record"]["success"], true);
    client
        .send(&relay::request(
            &session,
            "release",
            json!({"type": "fail-older"}),
        ))
        .unwrap();
    let failed = next(&client, "response");
    assert_eq!(failed["id"], "a");
    assert_eq!(failed["record"]["success"], false);
    assert_eq!(next(&client, "response")["id"], "release");
    quiet();
    hibernated(&client, &session);
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_keeps_an_update_refresh_after_its_sender_disconnects() {
    let scratch = Scratch::new("isrefresh");
    let sender = scratch.client();
    let observer = scratch.client();
    let project = scratch.0.join("project");
    assert_idle_timeout(&observer, Some(1), 1);
    let session = open_for_sweep(&sender, &project);
    attach_for_sweep(&sender, &session);
    let pid = agent_pids(&scratch).remove(0);
    let payload =
        json!({"requestId": "refresh", "method": "get_update_status", "params": {"refresh": true}})
            .to_string();
    sender
        .send(&relay::desktop(&session, "refresh", &payload))
        .unwrap();
    let barrier = relay::request(&session, "barrier", json!({"type": "get_state"}));
    assert_eq!(run_request(&sender, &barrier)["record"]["success"], true);
    drop(sender);
    let witness = open_for_sweep(&observer, &project);
    entry_where(&observer, &witness, |entry| entry["hibernated"] == true);
    awake_for_sweep(&observer, &session, "idle");
    assert!(running(&pid));
    std::fs::write(project.join("release-refresh"), "").unwrap();
    entry_where(&observer, &session, |entry| entry["hibernated"] == true);
    assert!(gone(&pid));
}

#[test]
fn idle_sweep_keeps_a_continuation_that_acknowledges_after_the_prior_turn() {
    let scratch = Scratch::new("iscont");
    // Keep the production floor: after the ack, the floor (not a promise
    // to match a future turn to this request) protects the gap to start.
    let client = client_with_production_idle_floor(&scratch);
    assert_idle_timeout(&client, Some(1), 1);
    let project = scratch.0.join("project");
    let session = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &session);
    sent(&client, &session, "run", json!({"type": "run"}), "working");
    client.send(&relay::request(&session, "continuation", json!({"type": "prompt", "streamingBehavior": "followUp", "message": "late-continuation"}))).unwrap();
    sent(
        &client,
        &session,
        "settle",
        json!({"type": "settle"}),
        "idle",
    );
    let pid = agent_pids(&scratch).remove(0);
    std::thread::sleep(Duration::from_secs(3));
    awake_for_sweep(&client, &session, "idle");
    assert!(running(&pid));
    // With no ack yet, even explicit hibernation must refuse after QUIET.
    assert_work_refuses_hibernation(&client, &session);
    std::fs::write(project.join("release-ack"), "").unwrap();
    let ack = next(&client, "response");
    assert_eq!(ack["id"], "continuation");
    assert_eq!(ack["record"]["success"], true);
    std::thread::sleep(Duration::from_secs(3));
    awake_for_sweep(&client, &session, "idle");
    std::fs::write(project.join("release-start"), "").unwrap();
    entry_where(&client, &session, |entry| entry["state"] == "working");
    assert_eq!(agent_pids(&scratch), std::slice::from_ref(&pid));
    assert!(running(&pid));
}

#[test]
fn idle_sweep_does_not_run_below_the_production_floor() {
    let scratch = Scratch::new("isfloor");
    let client = client_with_production_idle_floor(&scratch);
    assert_idle_timeout(&client, Some(1), 1);
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    let pid = agent_pids(&scratch).remove(0);
    std::thread::sleep(Duration::from_secs(3));
    awake_for_sweep(&client, &session, "idle");
    assert!(running(&pid));
    assert_idle_timeout(&client, None, 1);
}

#[test]
fn pure_reads_do_not_renew_activity_but_an_agent_event_does() {
    let scratch = Scratch::new("isevt");
    let client = scratch.client();
    assert_idle_timeout(&client, Some(0), 0);
    let project = scratch.0.join("project");
    let session = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &session);
    let before = awake_for_sweep(&client, &session, "idle");
    for params in [json!({}), json!({"refresh": false})] {
        let payload = json!({"requestId": "read", "method": "get_update_status", "params": params});
        let read = relay::desktop(&session, "read", &payload.to_string());
        assert_eq!(run_request(&client, &read)["record"]["success"], true);
    }
    let read = relay::request(&session, "commands", json!({"type": "get_commands"}));
    assert_eq!(run_request(&client, &read)["record"]["success"], true);
    assert_eq!(
        awake_for_sweep(&client, &session, "idle")["since"],
        before["since"]
    );
    quiet();
    let marker = project.join("emit-activity");
    std::fs::write(&marker, "").unwrap();
    let read = relay::request(&session, "state-with-event", json!({"type": "get_state"}));
    assert_eq!(run_request(&client, &read)["record"]["success"], true);
    std::fs::remove_file(marker).unwrap();
    let after = awake_for_sweep(&client, &session, "idle");
    assert!(
        after["since"].as_u64().unwrap() > before["since"].as_u64().unwrap(),
        "{after}"
    );
    assert_work_refuses_hibernation(&client, &session);
    quiet();
    hibernated(&client, &session);
}

#[test]
fn final_agent_state_blocks_hibernation_while_streaming_or_compacting() {
    for (name, flag) in [("isstream", "isStreaming"), ("iscompact", "isCompacting")] {
        let scratch = Scratch::new(name);
        let client = scratch.client();
        let project = scratch.0.join("project");
        let marker = project.join("agent-busy");
        std::fs::write(&marker, format!("{flag}\n")).unwrap();
        let session = open_for_sweep(&client, &project);
        assert_eq!(attach_for_sweep(&client, &session)["state"][flag], true);
        let pid = agent_pids(&scratch).remove(0);
        assert_work_refuses_hibernation(&client, &session);
        assert!(running(&pid));
        std::fs::write(marker, "\n").unwrap();
        hibernated(&client, &session);
        assert!(gone(&pid));
    }
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_skips_turns_questions_background_work_pending_closes_ended_and_sleeping() {
    let scratch = Scratch::new("isb");
    let client = scratch.client();
    let project = scratch.0.join("project");
    let working = [
        ("run", "working"),
        ("job", "working"),
        ("subagent", "working"),
        ("ask", "waiting"),
    ]
    .map(|(command, state)| {
        let session = open_for_sweep(&client, &project);
        attach_for_sweep(&client, &session);
        let reply = run_request(
            &client,
            &relay::request(
                &session,
                command,
                json!({"type": command, "tag": "question"}),
            ),
        );
        assert_eq!(reply["record"]["success"], true);
        awake_for_sweep(&client, &session, state);
        (session, state)
    });
    let closing = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &closing);
    client.send(&relay::close_undoable(&closing, 300)).unwrap();
    entry_where(&client, &closing, |entry| entry["closed"] == true);
    let ended = open_for_sweep(&client, &project);
    attach_for_sweep(&client, &ended);
    client
        .send(&relay::request(&ended, "end", json!({"type": "crash"})))
        .unwrap();
    entry_where(&client, &ended, |entry| entry["state"] == "error");
    let asleep = open_for_sweep(&client, &project);
    client.send(&relay::hibernate(&asleep)).unwrap();
    let slept = entry_where(&client, &asleep, |entry| entry["hibernated"] == true);
    let idle = open_for_sweep(&client, &project);
    assert_idle_timeout(&client, Some(1), 1);
    entry_where(&client, &idle, |entry| entry["hibernated"] == true);
    for (session, activity) in working {
        awake_for_sweep(&client, &session, activity);
    }
    assert_eq!(awake_for_sweep(&client, &closing, "idle")["closed"], true);
    assert_eq!(
        awake_for_sweep(&client, &ended, "error")["error"],
        "the agent exited with code 3"
    );
    client.send(&json!({"type": "list"})).unwrap();
    assert_eq!(
        entry_where(&client, &asleep, |entry| entry["hibernated"] == true),
        slept
    );
    for pid in agent_pids(&scratch).into_iter().take(5) {
        assert!(running(&pid), "the blocked agent {pid} no longer runs");
    }
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "debug-only idle floor")]
fn idle_sweep_skips_a_live_bot_assignment() {
    let scratch = Scratch::new("isi");
    bot_launcher(&scratch);
    let project = scratch.0.join("project");
    std::fs::write(project.join("assignment-turn"), "").unwrap();
    let client = scratch.client();
    let bot = assignment_bot(&scratch, &client);
    let assignment = submitted_assignment(
        &client,
        &assignment_submit(&bot, "sub", "one", "keep working"),
    );
    let run = run_request(&client, &bot_run("bot_assignment_start", &bot, &assignment));
    assert_eq!(run["state"], "delivered", "{run}");
    let session = run["sessionId"].as_str().unwrap();
    awake_for_sweep(&client, session, "working");
    // An ordinary idle agent provides evidence the sweep ran.
    let idle = open_for_sweep(&client, &project);
    assert_idle_timeout(&client, Some(1), 1);
    entry_where(&client, &idle, |entry| entry["hibernated"] == true);
    awake_for_sweep(&client, session, "working");
    let status = run_request(
        &client,
        &bot_run("bot_assignment_status", &bot, &assignment),
    );
    assert_eq!(status["sessionId"], session);
    assert_eq!(status["sessionAvailable"], true);
    let pids = std::fs::read_to_string(project.join("bot-pids")).unwrap();
    assert!(running(pids.lines().next().unwrap()));
}

#[test]
fn read_requests_do_not_renew_the_explicit_hibernation_quiet_window() {
    let scratch = Scratch::new("irq");
    let client = scratch.client();
    let session = open_for_sweep(&client, &scratch.0.join("project"));
    attach_for_sweep(&client, &session);
    let reply = run_request(
        &client,
        &relay::request(&session, "state", json!({"type": "get_state"})),
    );
    assert_eq!(reply["record"]["success"], true);
    assert_eq!(hibernated(&client, &session)["state"], "idle");
}

#[test]
fn hibernation_is_refused_while_a_turn_runs_or_a_question_waits() {
    let scratch = Scratch::new("hibt");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");

    sent(&client, &session, "1", json!({"type": "run"}), "working");
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["session"], session.as_str());
    assert_eq!(error["message"], "that session is running a turn");
    // The turn goes on, and ends as it would.
    sent(&client, &session, "2", json!({"type": "settle"}), "idle");
    sent(
        &client,
        &session,
        "3",
        json!({"type": "ask", "tag": "q1"}),
        "waiting",
    );
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session is waiting for an answer");
    // Answered, it may sleep.
    client
        .send(&relay::answer_to(
            &session,
            "q1",
            &pi_rpc::UiAnswer::Confirmed(true),
        ))
        .unwrap();
    next(&client, "resolved");
    // Answered, it may sleep: the resolved question is no work of its own.
    quiet();
    hibernated(&client, &session);
}

#[test]
fn hibernation_is_refused_with_background_work() {
    let scratch = Scratch::new("hibj");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");

    sent(&client, &session, "1", json!({"type": "job"}), "working");
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session has background work running");
    sent(&client, &session, "2", json!({"type": "jobend"}), "idle");
    quiet();
    hibernated(&client, &session);
}

#[test]
fn hibernation_is_refused_with_a_pending_close_or_an_ended_agent() {
    let scratch = Scratch::new("hibc");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    let open = |id: &str| {
        client
            .send(&relay::open(id, project.to_str().unwrap()))
            .unwrap();
        next(&client, "opened")["session"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // A close still undone for five minutes.
    let closed = open("o1");
    client.send(&relay::close_undoable(&closed, 300)).unwrap();
    entry_where(&client, &closed, |entry| entry["closed"] == true);
    let error = refused(&client, &relay::hibernate(&closed));
    assert_eq!(error["message"], "that session is closed");
    // Attaching undoes it, and it may sleep then.
    client.send(&relay::attach(&closed)).unwrap();
    next(&client, "snapshot");
    hibernated(&client, &closed);

    // And one whose agent failed stays listed, and is not put to sleep.
    let failed = open("o2");
    client.send(&relay::attach(&failed)).unwrap();
    next(&client, "snapshot");
    client
        .send(&relay::request(&failed, "1", json!({"type": "crash"})))
        .unwrap();
    entry_where(&client, &failed, |entry| entry["state"] == "error");
    let error = refused(&client, &relay::hibernate(&failed));
    assert_eq!(error["message"], "that session has ended");
}

#[test]
fn a_restarted_server_lists_a_hibernated_session_without_starting_it() {
    let scratch = Scratch::new("hibs");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let conversation = project.join("conversation.jsonl");
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    client
        .send(&relay::request(
            &session,
            "p1",
            json!({"type": "prompt", "message": "hi"}),
        ))
        .unwrap();
    next(&client, "response");
    waiting_for_its_file(&scratch);
    quiet();
    hibernated(&client, &session);
    assert_eq!(agents_started(&scratch).len(), 1);
    assert!(saved_sessions(&scratch).contains("\"hibernated\":true"));

    assert!(scratch.command("stop").output().unwrap().status.success());
    drop(client);

    // Started again, it is listed asleep, and nothing starts at boot.
    let client = scratch.client();
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["sessions"][0]["id"], session.as_str());
    assert_eq!(listed["sessions"][0]["hibernated"], true);
    assert_eq!(listed["sessions"][0]["state"], "idle");
    assert_eq!(
        agents_started(&scratch).len(),
        1,
        "an agent started at boot"
    );

    // Attaching wakes it, resuming its own conversation.
    client.send(&relay::attach(&session)).unwrap();
    let snapshot = next(&client, "snapshot");
    assert_eq!(
        snapshot["messages"][0]["content"],
        format!("resumed {}", conversation.display())
    );
    assert_eq!(agents_started(&scratch).len(), 2);
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0].get("hibernated"), None, "{listed}");
}

#[test]
fn a_hibernated_session_without_a_conversation_wakes_fresh_in_its_folder() {
    let scratch = Scratch::new("hibn");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    std::fs::create_dir_all(state_dir(&scratch)).unwrap();
    std::fs::write(
        state_dir(&scratch).join("sessions.json"),
        json!([{"id": "0123456789abcdef", "title": "project", "cwd": project,
            "sessionFile": null, "launch": null, "hibernated": true}])
        .to_string(),
    )
    .unwrap();

    let client = scratch.client();
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0]["hibernated"], true);
    assert_eq!(listed["sessions"][0]["title"], "project");
    assert!(
        agents_started(&scratch).is_empty(),
        "an agent started at boot"
    );

    // A fresh session in the same folder: no conversation to resume.
    client.send(&relay::attach("0123456789abcdef")).unwrap();
    let snapshot = next(&client, "snapshot");
    assert_eq!(snapshot["messages"][0]["content"], "hello");
    assert_eq!(agents_started(&scratch), ["--mode rpc"]);
    assert!(project.join("conversation.jsonl").is_file());
}

#[test]
fn an_old_sessions_file_without_hibernation_loads_and_starts_its_agent() {
    let scratch = Scratch::new("hibo");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let conversation = project.join("conversation.jsonl");
    std::fs::write(&conversation, "{}\n").unwrap();
    std::fs::create_dir_all(state_dir(&scratch)).unwrap();
    std::fs::write(
        state_dir(&scratch).join("sessions.json"),
        json!([{"id": "0123456789abcdef", "title": "project", "cwd": project,
            "sessionFile": conversation, "launch": null}])
        .to_string(),
    )
    .unwrap();

    let client = scratch.client();
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0]["id"], "0123456789abcdef");
    assert_eq!(listed["sessions"][0].get("hibernated"), None, "{listed}");
    assert_eq!(listed["sessions"][0]["restored"], true);
    client.send(&relay::attach("0123456789abcdef")).unwrap();
    assert_eq!(
        next(&client, "snapshot")["messages"][0]["content"],
        format!("resumed {}", conversation.display())
    );
    // Read once the agent has answered: the stand-in records its arguments
    // as it starts, which a slow runner may not have done when listing.
    assert_eq!(
        agents_started(&scratch),
        [format!("--mode rpc --session {}", conversation.display())]
    );
}

/// S4: a prompt written but not yet started (`agent_start` not come) is
/// work in flight; hibernate must refuse it, not kill the turn.
#[test]
fn hibernation_is_refused_while_a_prompt_is_still_starting() {
    let scratch = Scratch::new("hibp");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    client
        .send(&relay::request(
            &session,
            "p1",
            json!({"type": "latestart"}),
        ))
        .unwrap();
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session is running a turn");
    // Its turn goes on, and ends as it would.
    sent(&client, &session, "2", json!({"type": "settle"}), "idle");
}

/// S4: a request whose answer has not come back is work in flight too;
/// hibernating it would take the answer with the agent.
#[test]
fn hibernation_is_refused_while_a_request_awaits_its_answer() {
    let scratch = Scratch::new("hiba");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    client
        .send(&relay::request(&session, "p1", json!({"type": "slow"})))
        .unwrap();
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session is running a turn");
    // Its answer comes back as it would have, and then it may sleep.
    let response = next(&client, "response");
    assert_eq!(response["id"], "p1");
    quiet();
    hibernated(&client, &session);
}

#[test]
fn a_request_answered_or_refused_leaves_the_session_able_to_sleep() {
    let scratch = Scratch::new("hibr");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");

    // Answered, nothing of it is in flight.
    client
        .send(&relay::request(&session, "1", json!({"type": "other"})))
        .unwrap();
    next(&client, "response");
    quiet();
    hibernated(&client, &session);

    // Asleep, a request wakes it; its failed answer leaves nothing behind.
    client
        .send(&relay::request(&session, "2", json!({"type": "fails"})))
        .unwrap();
    let failed = next(&client, "response");
    assert_eq!(failed["record"]["success"], false, "{failed}");
    quiet();
    hibernated(&client, &session);

    // A prompt pi refuses is answered too, and leaves nothing behind.
    client
        .send(&relay::request(
            &session,
            "3",
            json!({"type": "prompt", "message": "reject"}),
        ))
        .unwrap();
    let rejected = next(&client, "response");
    assert_eq!(rejected["record"]["success"], false, "{rejected}");
    quiet();
    hibernated(&client, &session);
}

#[test]
fn a_refused_hibernation_leaves_the_saved_sessions_as_they_were() {
    let scratch = Scratch::new("hibd");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    waiting_for_its_file(&scratch);
    let saved = state_dir(&scratch).join("sessions.json");
    let before = std::fs::read(&saved).unwrap();

    // Its turn running: refused, and what a restart would bring back is
    // exactly what it was before the hibernate.
    sent(&client, &session, "1", json!({"type": "run"}), "working");
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session is running a turn");
    assert_eq!(
        std::fs::read(&saved).unwrap(),
        before,
        "a refused hibernate changed the saved sessions"
    );
}

#[test]
fn a_hibernated_session_closed_with_undo_keeps_its_window() {
    let scratch = Scratch::new("hibu");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    waiting_for_its_file(&scratch);
    hibernated(&client, &session);
    let saved = state_dir(&scratch).join("sessions.json");
    assert!(
        std::fs::read_to_string(&saved)
            .unwrap_or_default()
            .contains("\"hibernated\":true")
    );

    // Closed with a window while it sleeps: it keeps the window an awake
    // session has, listed closed (out of every sidebar) and out of the
    // sessions a restart brings back.
    client.send(&relay::close_undoable(&session, 60)).unwrap();
    let hidden = listed_where(&client, |listed| listed["sessions"][0]["closed"] == true);
    assert_eq!(hidden["sessions"][0]["id"], session.as_str());
    assert_eq!(hidden["sessions"][0]["state"], "idle");
    assert!(
        !std::fs::read_to_string(&saved)
            .unwrap_or_default()
            .contains(&session)
    );

    // Attached within the window: the close is undone, and it wakes as
    // attaching to a hibernated session does, on its own conversation. The
    // list and the snapshot come from threads of their own.
    client.send(&relay::attach(&session)).unwrap();
    let (mut snapshot, mut listed) = (None, None);
    while snapshot.is_none() || listed.is_none() {
        let message = plain::first_message(&client, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("attached: {snapshot:?}, {listed:?}"));
        match message["type"].as_str() {
            Some("snapshot") => snapshot = Some(message),
            Some("sessions") if message["sessions"][0].get("closed").is_none() => {
                listed = Some(message);
            }
            _ => {}
        }
    }
    assert_eq!(
        snapshot.unwrap()["messages"][0]["content"],
        format!("resumed {}", project.join("conversation.jsonl").display())
    );
    assert_eq!(listed.unwrap()["sessions"][0]["id"], session.as_str());
    assert!(
        std::fs::read_to_string(&saved)
            .unwrap_or_default()
            .contains(&session)
    );

    // Closed again and left alone, asleep this time: it keeps the window,
    // and past it it is unlisted, as there is no agent to stop.
    client.send(&relay::detach(&session)).unwrap();
    next(&client, "detached");
    hibernated(&client, &session);
    client.send(&relay::close_undoable(&session, 1)).unwrap();
    listed_where(&client, |listed| listed["sessions"][0]["closed"] == true);
    listed_where(&client, |listed| listed["sessions"] == json!([]));
    client.send(&relay::attach(&session)).unwrap();
    assert_eq!(
        next(&client, "error")["message"],
        "there is no such session"
    );
}

#[test]
fn a_hibernated_bot_session_still_counts_as_available_and_wakes_on_its_conversation() {
    let scratch = Scratch::new("br-hib");
    let project = scratch.0.join("project");
    let (client, bot, assignment) = prepare_bot_run(&scratch);
    let run = run_request(&client, &bot_run("bot_assignment_start", &bot, &assignment));
    assert_eq!(run["state"], "delivered", "{run}");
    let session = run["sessionId"].as_str().unwrap().to_string();
    // Its ask approved, it has nothing to do and may sleep.
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    let answer = relay::answer_to(&session, "consent", &pi_rpc::UiAnswer::Confirmed(true));
    client.send(&answer).unwrap();
    next(&client, "resolved");
    client.send(&relay::detach(&session)).unwrap();
    next(&client, "detached");
    quiet();
    hibernated(&client, &session);
    let pid = std::fs::read_to_string(project.join("bot-pids"))
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert!(gone(&pid), "the bot's agent still runs");
    // Its work is not done with: a listed session that wakes is available.
    let status = run_request(
        &client,
        &bot_run("bot_assignment_status", &bot, &assignment),
    );
    assert_eq!(status["sessionAvailable"], true, "{status}");

    // Attaching wakes it: the same bot conversation, resumed.
    client.send(&relay::attach(&session)).unwrap();
    assert_eq!(
        next(&client, "snapshot")["messages"][0]["content"],
        "normal snapshot"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("bot-launches")).unwrap(),
        "launch\nlaunch\nresume\n"
    );
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0].get("hibernated"), None, "{listed}");
}

#[test]
fn two_clients_waking_a_hibernated_session_start_one_agent() {
    let scratch = Scratch::new("hibw");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    client
        .send(&relay::request(
            &session,
            "p1",
            json!({"type": "prompt", "message": "hi"}),
        ))
        .unwrap();
    next(&client, "response");
    waiting_for_its_file(&scratch);
    quiet();
    hibernated(&client, &session);

    // Two clients attach at the same time: one agent starts, both follow it.
    let first = scratch.client();
    let second = scratch.client();
    std::thread::scope(|scope| {
        for connection in [&first, &second] {
            let session = session.clone();
            scope.spawn(move || connection.send(&relay::attach(&session)).unwrap());
        }
    });
    let resume = format!("resumed {}", project.join("conversation.jsonl").display());
    assert_eq!(next(&first, "snapshot")["messages"][0]["content"], resume);
    assert_eq!(next(&second, "snapshot")["messages"][0]["content"], resume);
    assert_eq!(
        agents_started(&scratch).len(),
        2,
        "{:?}",
        agents_started(&scratch)
    );
    assert_eq!(agent_pids(&scratch).len(), 2);
}

/// R3/R4: a session that hibernated is not woken by a message the server
/// refuses: no agent starts for it, and it stays asleep, saved as it was.
#[test]
fn a_refused_request_does_not_wake_a_hibernated_session() {
    let scratch = Scratch::new("hibrv");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    waiting_for_its_file(&scratch);
    hibernated(&client, &session);
    let started = agents_started(&scratch);
    let pids = agent_pids(&scratch);
    let saved = std::fs::read(state_dir(&scratch).join("sessions.json")).unwrap();

    // An Agent UI event the host can't tag is refused, and nothing wakes for
    // it: the refusal comes from the server, not from the agent.
    let error = refused(
        &client,
        &relay::request(
            &session,
            "ui1",
            json!({"type": "prompt", "message": "/gentle-ui:event not-an-object"}),
        ),
    );
    assert_eq!(error["session"], session.as_str());
    assert_eq!(error["message"], "an Agent UI event must be a JSON object");
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0]["hibernated"], true, "{listed}");
    assert_eq!(
        agents_started(&scratch),
        started,
        "a refused request started an agent"
    );
    assert_eq!(agent_pids(&scratch), pids);
    assert_eq!(
        std::fs::read(state_dir(&scratch).join("sessions.json")).unwrap(),
        saved,
        "a refused request changed the saved sessions"
    );
}

/// R3/R4: the same for an answer that fits no open question.
#[test]
fn an_answer_that_fits_no_open_question_does_not_wake_a_hibernated_session() {
    let scratch = Scratch::new("hibav");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    waiting_for_its_file(&scratch);
    hibernated(&client, &session);
    let started = agents_started(&scratch);
    let pids = agent_pids(&scratch);

    // No question of that id was ever open, so the answer goes nowhere.
    let error = refused(
        &client,
        &relay::answer_to(&session, "ghost", &pi_rpc::UiAnswer::Confirmed(true)),
    );
    assert_eq!(error["session"], session.as_str());
    assert_eq!(
        error["message"],
        "that question was already answered, or it expired"
    );
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0]["hibernated"], true, "{listed}");
    assert_eq!(
        agents_started(&scratch),
        started,
        "a refused answer started an agent"
    );
    assert_eq!(agent_pids(&scratch), pids);
}

/// R1/R3: between a prompt's answer and its `agent_start` a session looks
/// idle for an instant. An explicit hibernate that recent is refused, so a
/// turn that is on its way is not slept on; once it is quiet again, it may
/// sleep.
#[test]
fn hibernation_is_refused_right_after_a_prompt_until_it_goes_quiet() {
    let scratch = Scratch::new("hibq");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");

    // Hold agent_start until the refusal so this checks the quiet window,
    // not the running-turn guard.
    client
        .send(&relay::request(
            &session,
            "p1",
            json!({"type": "prompt", "message": "held-turn"}),
        ))
        .unwrap();
    next(&client, "response");
    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(error["message"], "that session is running a turn");
    assert_eq!(
        agents_started(&scratch).len(),
        1,
        "the refused hibernate started an agent"
    );

    // Release the turn only now; once it settles it may sleep.
    sent(
        &client,
        &session,
        "start",
        json!({"type": "run"}),
        "working",
    );
    sent(&client, &session, "2", json!({"type": "settle"}), "idle");
    quiet();
    hibernated(&client, &session);
    assert_eq!(agents_started(&scratch).len(), 1);
}

/// R3: a Desktop request wakes a hibernated session, as the docs say, and
/// its answer comes back to the client that asked, its `requestId` as sent.
#[test]
fn a_desktop_request_wakes_a_hibernated_session() {
    let scratch = Scratch::new("hibdesk");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    waiting_for_its_file(&scratch);
    hibernated(&client, &session);

    let payload = json!({"requestId": "desktop-7", "method": "get_config",
        "params": {"store": "profiles"}})
    .to_string();
    client
        .send(&relay::desktop(&session, "d1", &payload))
        .unwrap();
    // Its answer and the widget that carries it come from threads of their
    // own, in either order.
    let (mut answered, mut widget) = (None, None);
    while answered.is_none() || widget.is_none() {
        let message = plain::first_message(&client, Duration::from_secs(10))
            .unwrap_or_else(|| panic!("answered: {answered:?}, widget: {widget:?}"));
        match message["type"].as_str() {
            Some("response") if message["id"] == "d1" => answered = Some(message),
            Some("event") if message["record"]["widgetKey"] == "gentle-desktop-rpc" => {
                widget = Some(message)
            }
            _ => {}
        }
    }
    assert_eq!(answered.unwrap()["record"]["success"], true);
    let lines = widget.unwrap()["record"]["widgetLines"].clone();
    let line: Value = serde_json::from_str(lines[0].as_str().unwrap()).unwrap();
    assert_eq!(line["requestId"], "desktop-7", "{line}");
    // It woke: one more agent, and the list says awake.
    assert_eq!(
        agents_started(&scratch).len(),
        2,
        "{:?}",
        agents_started(&scratch)
    );
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0].get("hibernated"), None, "{listed}");
}

/// R1: a conversation file that can't be read is never slept on: hibernation
/// is refused with why, and the session stays awake as it was.
#[test]
fn hibernation_is_refused_when_its_conversation_file_cannot_be_read() {
    let scratch = Scratch::new("hibread");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    // Its agent answers `get_state` with a failure from now on.
    client
        .send(&relay::request(&session, "s1", json!({"type": "no-state"})))
        .unwrap();
    assert_eq!(next(&client, "response")["id"], "s1");
    quiet();

    let error = refused(&client, &relay::hibernate(&session));
    assert_eq!(
        error["message"],
        "could not read its conversation file; it was not put to sleep"
    );
    // Awake, as it was: nothing stopped for a file that may be stale.
    client.send(&json!({"type": "list"})).unwrap();
    let listed = next(&client, "sessions");
    assert_eq!(listed["sessions"][0].get("hibernated"), None, "{listed}");
    let pid = agent_pids(&scratch).first().cloned().unwrap();
    assert!(running(&pid), "{pid} was stopped by a refused hibernate");
}

/// R4: the hibernate reads its conversation file under the session's wake
/// gate, so a client's message written meanwhile waits for the sleep and is
/// then delivered to the agent that wakes it: nothing is lost, one agent is
/// left running and the session ends awake.
#[test]
fn a_client_message_during_a_hibernate_is_delivered_and_wakes_it() {
    let scratch = Scratch::new("hibrace");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    let writer = scratch.client();
    writer.send(&relay::attach(&session)).unwrap();
    next(&writer, "snapshot");
    // Its next `get_state` is answered two seconds later, from a subshell, so
    // the agent reads commands meanwhile.
    client
        .send(&relay::request(
            &session,
            "s1",
            json!({"type": "slow-state"}),
        ))
        .unwrap();
    assert_eq!(next(&client, "response")["id"], "s1");
    quiet();
    let first = agent_pids(&scratch);
    assert_eq!(first.len(), 1, "{first:?}");

    // It goes to sleep while its file is read.
    client.send(&relay::hibernate(&session)).unwrap();
    // Until the agent is asked for its conversation file: from here the
    // hibernate holds the session's wake gate.
    let reading = state_dir(&scratch).join("slow-state-read");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !reading.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the hibernate never read its conversation file"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Another client writes meanwhile: the write waits for the sleep.
    writer
        .send(&relay::request(
            &session,
            "p1",
            json!({"type": "prompt", "message": "hi"}),
        ))
        .unwrap();
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
    // Then it reaches the agent its wake starts, and is answered as usual.
    assert_eq!(next(&writer, "response")["id"], "p1");
    listed_where(&client, |listed| {
        listed["sessions"][0].get("hibernated").is_none()
    });
    // One agent at the end, the woken one, with the message delivered to it.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let pids = agent_pids(&scratch);
        if pids.len() == 2 && gone_now(&first[0]) && running(&pids[1]) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "agents: {pids:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(running_agents(&scratch), 1, "{:?}", agent_pids(&scratch));
}

/// R3: an asleep bot whose conversation file is gone comes back the way an
/// awake one does: not listed, kept for a later run, and its assignment says
/// why it isn't available.
#[test]
fn a_hibernated_bot_whose_conversation_is_gone_is_not_restored() {
    let scratch = Scratch::new("br-hib-gone");
    let project = scratch.0.join("project");
    let (client, bot, assignment) = prepare_bot_run(&scratch);
    drop(client);
    assert!(scratch.command("stop").output().unwrap().status.success());
    let state = dunce::canonicalize(scratch.0.join("state")).unwrap();
    let bot_id = bot.as_str().unwrap();
    let sid = "0123456789abcdef";
    let gone = scratch
        .0
        .join("account/agent/sessions/--project--/gone.jsonl");
    // Hand-written: it was asleep when the server stopped, and its
    // conversation file is gone when the server starts again.
    std::fs::write(
        state.join("sessions.json"),
        json!([{"id":sid, "title":"Notes", "cwd":project, "sessionFile":gone,
            "launch":null, "botId":bot, "hibernated": true}])
        .to_string(),
    )
    .unwrap();
    let aid = assignment["id"].as_str().unwrap();
    std::fs::write(
        state.join(format!("bot-{bot_id}-assignments.{aid}.run.json")),
        json!({"sessionId": sid, "state":"delivered", "reason":null}).to_string(),
    )
    .unwrap();
    assert!(!gone.exists());

    let offline = scratch.client();
    offline.send(&json!({"type": "list"})).unwrap();
    assert_eq!(
        next(&offline, "sessions")["sessions"],
        json!([]),
        "an asleep bot without its conversation is listed"
    );
    let status = bot_run("bot_assignment_status", &bot, &assignment);
    let unavailable = run_request(&offline, &status);
    assert_eq!(unavailable["state"], "delivered");
    assert_eq!(unavailable["sessionAvailable"], false, "{unavailable}");
    assert_eq!(
        unavailable["unavailableReason"],
        "could not restore the bot session; its saved conversation was retained"
    );
    // Nothing starts at boot, and it stays saved for a later run.
    assert!(!project.join("bot-pids").exists());
    assert!(saved_sessions(&scratch).contains(sid));
}

/// R3/R4 (verifier probe): a Desktop request the server refuses does not wake
/// a hibernated session either. A payload without a `requestId` is refused as
/// the message is read, before any session is touched, so nothing wakes.
#[test]
fn a_refused_desktop_request_does_not_wake_a_hibernated_session() {
    let scratch = Scratch::new("hibdeskv");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    waiting_for_its_file(&scratch);
    hibernated(&client, &session);
    let started = agents_started(&scratch);
    let pids = agent_pids(&scratch);

    let error = refused(
        &client,
        &relay::desktop(&session, "d1", "{\"method\":\"x\"}"),
    );
    assert_eq!(error["session"], session.as_str());
    assert_eq!(
        error["message"],
        "a desktop payload's requestId must be text of 1 to 64 bytes"
    );
    assert_eq!(
        agents_started(&scratch),
        started,
        "a refused desktop request started an agent"
    );
    assert_eq!(agent_pids(&scratch), pids);
    client.send(&json!({"type": "list"})).unwrap();
    assert_eq!(next(&client, "sessions")["sessions"][0]["hibernated"], true);
}

/// A restart holds the same per-session wake lock as hibernate and wake, so a
/// restart that lands while a hibernate reads its conversation file waits for
/// it: the sleep completes, the restart then starts one agent, and no session
/// is left with two agents or following one nobody owns.
#[test]
fn a_restart_during_a_hibernate_leaves_one_agent_and_awake() {
    let scratch = Scratch::new("hibrestart");
    let project = std::fs::canonicalize(scratch.project().join("project")).unwrap();
    let client = scratch.client();
    client
        .send(&relay::open("o1", project.to_str().unwrap()))
        .unwrap();
    let session = next(&client, "opened")["session"]
        .as_str()
        .unwrap()
        .to_string();
    client.send(&relay::attach(&session)).unwrap();
    next(&client, "snapshot");
    // Its `get_state` is answered two seconds later, so the hibernate's read
    // is in flight while another client restarts it.
    client
        .send(&relay::request(
            &session,
            "s1",
            json!({"type": "slow-state"}),
        ))
        .unwrap();
    assert_eq!(next(&client, "response")["id"], "s1");
    quiet();
    let first = agent_pids(&scratch);
    assert_eq!(first.len(), 1, "{first:?}");
    let restarting = scratch.client();

    client.send(&relay::hibernate(&session)).unwrap();
    // Until the agent is asked for its conversation file, so the restart lands
    // inside that read rather than before it.
    let reading = state_dir(&scratch).join("slow-state-read");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !reading.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the hibernate never read its conversation file"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    restarting
        .send(&relay::restart(
            &session,
            project.to_str().unwrap(),
            None,
            None,
        ))
        .unwrap();

    // The hibernate took the gate before its read, so the restart waited for
    // both: the sleep completes, and the restart follows it.
    entry_where(&client, &session, |entry| entry["hibernated"] == true);
    // One agent, the restarted one: nothing was orphaned and nothing slept it.
    // The stand-in writes its pid once it is up, so this waits for it.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let pids = agent_pids(&scratch);
        if pids.len() == 2 && gone_now(&first[0]) && running(&pids[1]) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "agents: {pids:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(running_agents(&scratch), 1, "{:?}", agent_pids(&scratch));
    // The restart registered its agent: the list says the session is awake.
    let listed = listed_where(&client, |listed| {
        listed["sessions"][0].get("hibernated").is_none()
    });
    assert_eq!(listed["sessions"][0]["id"], session.as_str());
    assert!(!saved_sessions(&scratch).contains("\"hibernated\":true"));
}

#[test]
fn phone_private_bot_create_is_owner_only_and_forwards_to_the_relay() {
    let scratch = Scratch::new("webcreate");
    let tailscale = stand_in_tailscale(&scratch);
    tailnet_status(&scratch, json!(null));
    let port = free_port();
    let started = scratch
        .command("start")
        .arg(format!("--web={port}"))
        .env("GENTLE_SHELL_TAILSCALE", &tailscale)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let relay = scratch.client();
    let existing = assignment_bot(&scratch, &relay);
    relay.send(&relay::make_host(&[])).unwrap();
    let web = web_of(&relay);
    assert_eq!(web.error, None);
    let phone = (port, web.prefix.as_str());
    let owner = Some("me@example.com");
    let mut events = Events::open_with_login(phone, "/api/events", owner);
    while events.next_of("machines")[0]["status"] != "connected" {}

    let route = "/api/bot-create";
    let request = bot_create(&scratch, "create-phone");
    let mut create = request["bot"].clone();
    create["machine"] = json!("this");
    let unchanged = listed_bots(&relay);
    let other_login = Some("user8@example.com");
    assert_eq!(
        http(phone, "POST", route, other_login, Some(&create)),
        (
            403,
            json!({"error": "user8@example.com is not this machine's owner in Tailscale"})
        )
    );
    assert_eq!(listed_bots(&relay), unchanged);
    let mut extra = create.clone();
    extra["force"] = json!(true);
    assert_eq!(
        http(phone, "POST", route, owner, Some(&extra)),
        (
            400,
            json!({"error": "expected only machine, name, cwd and instructions"})
        )
    );
    assert_eq!(
        http(phone, "GET", route, owner, None),
        (405, json!({"error": "that method is not served there"}))
    );
    let mut unnamed = create.clone();
    unnamed["name"] = json!("   ");
    assert_eq!(
        http(phone, "POST", route, owner, Some(&unnamed)),
        (
            400,
            json!({"error": "name must be nonblank text of up to 128 bytes without control characters"})
        )
    );
    let mut instructionless = create.clone();
    instructionless["instructions"] = json!("");
    assert_eq!(
        http(phone, "POST", route, owner, Some(&instructionless)),
        (
            400,
            json!({"error": "instructions must be nonblank text of up to 8192 bytes without NUL"})
        )
    );
    let mut unknown = create.clone();
    unknown["machine"] = json!("nope");
    assert_eq!(
        http(phone, "POST", route, owner, Some(&unknown)),
        (404, json!({"error": "there is no machine \"nope\""}))
    );
    assert_eq!(listed_bots(&relay), unchanged);

    let (status, answer) = http(phone, "POST", route, owner, Some(&create));
    assert_eq!(status, 200, "{answer}");
    let mut bot = request["bot"].clone();
    let id = answer["bot"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert_eq!(id.len(), 16);
    assert!(
        id.bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );
    bot["id"] = json!(id);
    bot["cwd"] = json!(dunce::canonicalize(bot["cwd"].as_str().unwrap()).unwrap());
    assert_eq!(answer, json!({"machine": "this", "bot": bot}));
    let listed = listed_bots(&relay);
    assert_eq!(listed.len(), unchanged.len() + 1, "{listed:?}");
    assert!(listed.contains(&json!(id)), "{listed:?}");
    assert!(listed.contains(&existing), "{listed:?}");
}
