#![forbid(unsafe_code)]
//! The `openchums` command-line client (SPEC §15.3, ADR-0031). `init` pairs this CLI with local access to
//! the home and `start` runs the runtime in the foreground; every other command is a Client API call
//! through the typed SDK, so the CLI has no authority a remote client lacks (INV-04).
use openchums_client_sdk::{Client, ClientError};
use openchums_daemon::{CLI_TOKEN_FILE, CLIENT_API_URL_FILE, DaemonOptions, SECRETS_PASSPHRASE_ENV};
use openchums_protocol::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    pin::Pin,
    time::Duration,
};

/// Exit code for a command that failed.
pub const EXIT_FAILED: i32 = 1;
/// Exit code for a command line that cannot be understood.
pub const EXIT_USAGE: i32 = 2;

pub const USAGE: &str = "usage: openchums [--home DIR] [--url URL] <command> …

  init [--name NAME]                    create the home and pair this CLI (local access)
  start                                 run the runtime here until Ctrl-C
  status                                what each Chum is doing
  chums [create NAME --timezone TZ --locale L]
  chat [--chum C] [--task ID] [MESSAGE…] send a message (or each line of stdin) and print the reply
  tasks [--chum C] [--all] | tasks show ID | tasks cancel ID
  approve [--chum C] | approve ID [--yes] | approve ID --deny
  grants [--chum C] | grants create --tool T --ceiling C [--dest D]… [--days N] [--daily N] [--allow-tainted]
         | grants revoke ID
  connectors | connectors install DIR [--untrusted] | configure ID KEY=VALUE… | enable ID [--allow-untrusted]
             | disable ID | remove ID | update ID DIR [--hash H] | classify ID TOOL EFFECT|none
  skills [--chum C] | skills show|check|publish|confirm|retire NAME VERSION [--chum C]
  skills attest NAME VERSION CASE SOURCE [--chum C]
  usage [--chum C] [--task ID]
  signin                                sign in to ChatGPT: open the link anywhere and enter the code
  signout                               sign out of ChatGPT and delete the stored credentials
  doctor                                runtime health checks";

/// A failed command: a plain-language message and the process exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    pub message: String,
    pub code: i32,
}

fn usage(message: impl Into<String>) -> CliError {
    CliError {
        message: format!("{}\n\n{USAGE}", message.into()),
        code: EXIT_USAGE,
    }
}
fn failed(message: impl Into<String>) -> CliError {
    CliError {
        message: message.into(),
        code: EXIT_FAILED,
    }
}
impl From<ClientError> for CliError {
    fn from(e: ClientError) -> Self {
        failed(e.to_string())
    }
}
impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        failed(format!("output failed: {e}"))
    }
}

pub type StopSignal = Pin<Box<dyn Future<Output = ()> + Send>>;
pub type Configure = Box<dyn FnOnce(&mut DaemonOptions) + Send>;

/// What the CLI takes from its process, injectable for tests.
pub struct Env {
    /// `$OPENCHUMS_HOME`.
    pub openchums_home: Option<PathBuf>,
    /// `$HOME`, for the default home `~/.openchums`.
    pub user_home: Option<PathBuf>,
    /// `start`: adjusts the daemon's options (tests give it an engine and a clock).
    pub configure: Option<Configure>,
    /// `start`: stops the runtime when it resolves; SIGINT or SIGTERM by default.
    pub stop: Option<StopSignal>,
    /// Answers to confirmation prompts, and `chat` messages when none are given.
    pub input: Box<dyn BufRead + Send>,
    /// How long `chat` waits for a reply.
    pub reply_wait: Duration,
}

impl Env {
    pub fn from_process() -> Self {
        Self {
            openchums_home: std::env::var_os("OPENCHUMS_HOME").map(PathBuf::from),
            user_home: std::env::home_dir(),
            configure: None,
            stop: None,
            input: Box::new(std::io::BufReader::new(std::io::stdin())),
            reply_wait: Duration::from_secs(300),
        }
    }
}

const VALUE_FLAGS: &[&str] = &[
    "home", "url", "name", "chum", "task", "tool", "ceiling", "dest", "days", "daily", "hash", "timezone",
    "locale",
];
const BOOL_FLAGS: &[&str] = &[
    "all",
    "yes",
    "deny",
    "untrusted",
    "allow-untrusted",
    "allow-tainted",
];

/// A parsed command line: positional words and `--flag [value]` options.
#[derive(Debug, Default)]
struct Line {
    words: Vec<String>,
    values: BTreeMap<String, Vec<String>>,
    switches: Vec<String>,
}

impl Line {
    fn parse(args: &[String]) -> Result<Self, CliError> {
        let mut line = Line::default();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--" {
                line.words.extend(it.by_ref().cloned());
                break;
            }
            if let Some(flag) = a.strip_prefix("--") {
                let (name, inline) = match flag.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_owned())),
                    None => (flag, None),
                };
                if VALUE_FLAGS.contains(&name) {
                    let v = match inline {
                        Some(v) => v,
                        None => it
                            .next()
                            .cloned()
                            .ok_or_else(|| usage(format!("--{name} needs a value")))?,
                    };
                    line.values.entry(name.to_owned()).or_default().push(v);
                } else if BOOL_FLAGS.contains(&name) && inline.is_none() {
                    line.switches.push(name.to_owned());
                } else {
                    return Err(usage(format!("unknown option --{name}")));
                }
            } else {
                line.words.push(a.clone());
            }
        }
        Ok(line)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).and_then(|v| v.last()).map(String::as_str)
    }
    fn all(&self, name: &str) -> Vec<String> {
        self.values.get(name).cloned().unwrap_or_default()
    }
    fn on(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }
    fn word(&self, i: usize, what: &str) -> Result<&str, CliError> {
        self.words
            .get(i)
            .map(String::as_str)
            .ok_or_else(|| usage(format!("missing {what}")))
    }
}

fn parse<T: serde::de::DeserializeOwned>(value: Value, what: &str) -> Result<T, CliError> {
    serde_json::from_value(value).map_err(|_| usage(format!("{what} is not valid")))
}

fn when(at: EpochMs) -> String {
    jiff::Timestamp::from_millisecond(at.get())
        .map(|t| t.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|_| at.get().to_string())
}

fn name_of<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

struct Ctx<'a> {
    home: PathBuf,
    url: Option<String>,
    out: &'a mut (dyn Write + Send + Sync),
}

impl Ctx<'_> {
    fn say(&mut self, text: impl AsRef<str>) -> Result<(), CliError> {
        writeln!(self.out, "{}", text.as_ref())?;
        Ok(())
    }

    async fn client(&self) -> Result<Client, CliError> {
        let token = openchums_daemon::read_cli_token(&self.home.join(CLI_TOKEN_FILE)).map_err(|_| {
            failed(format!(
                "This CLI is not paired with {}; run `openchums init` first.",
                self.home.display()
            ))
        })?;
        let url = match &self.url {
            Some(u) => u.clone(),
            None => std::fs::read_to_string(self.home.join(CLIENT_API_URL_FILE))
                .map(|u| u.trim().to_owned())
                .map_err(|_| failed("The runtime is not running; start it with `openchums start`."))?,
        };
        Client::connect(&url, token.trim()).await.map_err(|e| match e {
            ClientError::Connect(why) => failed(format!(
                "The runtime at {url} cannot be reached ({why}); start it with `openchums start`."
            )),
            e => e.into(),
        })
    }
}

/// The Chum a command is about: `--chum` by id or name, or the only one.
async fn chum(c: &Client, line: &Line) -> Result<Chum, CliError> {
    let chums = c.call::<ChumListMethod>(NoParams {}).await?.chums;
    match line.value("chum") {
        Some(want) => chums
            .into_iter()
            .find(|x| x.id.as_str() == want || x.name.as_str().eq_ignore_ascii_case(want))
            .ok_or_else(|| failed(format!("No Chum is called {want}."))),
        None => match chums.len() {
            0 => Err(failed(
                "There is no Chum yet; create one with `openchums chums create NAME`.",
            )),
            1 => Ok(chums.into_iter().next().expect("one")),
            _ => Err(failed("There are several Chums; choose one with --chum.")),
        },
    }
}

/// Run one command line. Output goes to `out`; the error carries the message and exit code.
pub async fn run(args: &[String], env: Env, out: &mut (dyn Write + Send + Sync)) -> Result<(), CliError> {
    let line = Line::parse(args)?;
    let home = match line.value("home") {
        Some(h) => PathBuf::from(h),
        None => match (&env.openchums_home, &env.user_home) {
            (Some(h), _) => h.clone(),
            (None, Some(u)) => u.join(".openchums"),
            (None, None) => return Err(usage("set --home or OPENCHUMS_HOME")),
        },
    };
    let mut ctx = Ctx {
        home,
        url: line.value("url").map(str::to_owned),
        out,
    };
    let Some(command) = line.words.first().cloned() else {
        return Err(usage("no command given"));
    };
    let rest = Line {
        words: line.words[1..].to_vec(),
        values: line.values.clone(),
        switches: line.switches.clone(),
    };
    match command.as_str() {
        "help" => ctx.say(USAGE),
        "init" => init(&mut ctx, &rest),
        "start" => start(&mut ctx, env).await,
        "status" => status(&mut ctx).await,
        "chums" => chums(&mut ctx, &rest).await,
        "chat" => chat(&mut ctx, &rest, env).await,
        "tasks" => tasks(&mut ctx, &rest).await,
        "approve" => approve(&mut ctx, &rest, env).await,
        "grants" => grants(&mut ctx, &rest).await,
        "connectors" => connectors(&mut ctx, &rest).await,
        "skills" => skills(&mut ctx, &rest).await,
        "usage" => usage_report(&mut ctx, &rest).await,
        "doctor" => doctor(&mut ctx).await,
        "signin" => sign_in(&mut ctx).await,
        "signout" => {
            let c = ctx.client().await?;
            c.call::<EngineSignOutMethod>(NoParams {}).await?;
            ctx.say("Signed out of ChatGPT.")
        }
        other => Err(usage(format!("unknown command {other}"))),
    }
}

fn init(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let token_file = ctx.home.join(CLI_TOKEN_FILE);
    if token_file.exists() {
        return Err(failed(format!(
            "{} is already initialized; this CLI is paired.",
            ctx.home.display()
        )));
    }
    let name = line.value("name").unwrap_or("CLI");
    let (client, token) = openchums_daemon::pair_local(&ctx.home, name).map_err(|e| CliError {
        message: e.message.clone(),
        code: e.exit_code(),
    })?;
    write_private(&token_file, token.as_bytes())?;
    ctx.say(format!("Initialized {}.", ctx.home.display()))?;
    ctx.say(format!(
        "Paired this CLI as client {} ({}).",
        client.id, client.name
    ))?;
    ctx.say("Start the runtime with `openchums start`.")
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let mut f = openchums_daemon::create_cli_token_file(path)
        .map_err(|e| failed(format!("{} cannot be written: {e}", path.display())))?;
    f.write_all(bytes)
        .map_err(|e| failed(format!("{} cannot be written: {e}", path.display())))
}

async fn start(ctx: &mut Ctx<'_>, env: Env) -> Result<(), CliError> {
    let mut options = DaemonOptions::new(&ctx.home);
    options.secrets_passphrase = std::env::var(SECRETS_PASSPHRASE_ENV).ok();
    if let Some(f) = env.configure {
        f(&mut options);
    }
    let daemon = openchums_daemon::Daemon::start(options)
        .await
        .map_err(|e| CliError {
            message: e.message.clone(),
            code: e.exit_code(),
        })?;
    ctx.say(format!(
        "OpenChums is running at {}. Press Ctrl-C to stop.",
        daemon.client_api.url()
    ))?;
    let stop = match env.stop {
        Some(s) => s,
        #[cfg(windows)]
        None => Box::pin(async {
            let _ = tokio::signal::ctrl_c().await;
        }),
        #[cfg(unix)]
        None => Box::pin(async {
            use tokio::signal::unix::{SignalKind, signal};
            match (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) {
                (Ok(mut term), Ok(mut int)) => {
                    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
                }
                _ => std::future::pending::<()>().await,
            }
        }),
    };
    stop.await;
    daemon.shutdown().await;
    ctx.say("Stopped.")
}

async fn status(ctx: &mut Ctx<'_>) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let info = c.call::<RuntimeInfoMethod>(NoParams {}).await?;
    let mut head = format!("OpenChums {}", info.version);
    if info.paused {
        head += ", paused";
    }
    if !info.engine {
        head += ", no model engine (tasks wait with model_unavailable)";
    }
    ctx.say(head)?;
    let chums = c.call::<ChumListMethod>(NoParams {}).await?.chums;
    if chums.is_empty() {
        ctx.say("No Chums yet.")?;
    }
    for chum in chums {
        let a = c
            .call::<ActivityList>(ChumRef {
                chum_id: chum.id.clone(),
            })
            .await?;
        ctx.say(format!(
            "{}: {}{}",
            chum.name,
            name_of(&a.headline),
            if a.paused { " (paused)" } else { "" }
        ))?;
        for e in a.activities {
            let mut text = format!("  - {}: {}", name_of(&e.kind), e.title);
            if e.parked {
                text += " (parked)";
            }
            if let Some(b) = e.blocked {
                text += &format!(" ({}: {})", name_of(&b.reason), b.message);
            }
            ctx.say(text)?;
        }
    }
    Ok(())
}

async fn chums(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let c = ctx.client().await?;
    match line.words.first().map(String::as_str) {
        None => {
            for x in c.call::<ChumListMethod>(NoParams {}).await?.chums {
                ctx.say(format!(
                    "{}  {}{}",
                    x.id,
                    x.name,
                    if x.paused { " (paused)" } else { "" }
                ))?;
            }
            Ok(())
        }
        Some("create") => {
            let p: ChumCreateParams = parse(
                json!({"name": line.word(1, "a name")?,
                    "timezone": line.value("timezone").unwrap_or("UTC"),
                    "locale": line.value("locale").unwrap_or("en-US")}),
                "the name, time zone or locale",
            )?;
            let x = c.call::<ChumCreate>(p).await?;
            ctx.say(format!("Created {} ({}).", x.name, x.id))
        }
        Some(other) => Err(usage(format!("unknown chums command {other}"))),
    }
}

async fn chat(ctx: &mut Ctx<'_>, line: &Line, mut env: Env) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let chum = chum(&c, line).await?;
    // Learn where the stream stands, then follow it from there (ADR-0027).
    let latest = c
        .subscribe(&chum.id, MAX_SAFE_INTEGER as u64)
        .await?
        .latest_seq
        .get();
    c.subscribe(&chum.id, latest).await?;
    let messages: Vec<String> = if line.words.is_empty() {
        let mut all = vec![];
        let mut text = String::new();
        while env.input.read_line(&mut text).map_err(CliError::from)? > 0 {
            if !text.trim().is_empty() {
                all.push(text.trim().to_owned());
            }
            text.clear();
        }
        all
    } else {
        vec![line.words.join(" ")]
    };
    for text in messages {
        let mut p = json!({"chumId": chum.id, "text": text});
        if let Some(t) = line.value("task") {
            p["taskId"] = json!(t);
        }
        let sent = c
            .call::<ConversationSend>(parse(p, "the message or task")?)
            .await?;
        if let Some(reply) = &sent.reply {
            ctx.say(message_text(reply))?;
            continue;
        }
        if let Some(b) = &sent.blocked {
            ctx.say(format!("(no reply for now: {})", b.message))?;
            continue;
        }
        if sent.route == ConversationRoute::Parked {
            ctx.say("(the lesson is parked; say “let's continue the … lesson” to go back)")?;
        }
        let reply = wait_reply(&c, &sent, env.reply_wait).await;
        match reply {
            Some(m) => ctx.say(message_text(&m))?,
            None => ctx.say(if sent.route == ConversationRoute::Task {
                "(the task has your answer and continues; `openchums tasks` shows it)"
            } else {
                "(no reply yet; it will be in the conversation history)"
            })?,
        }
    }
    Ok(())
}

fn message_text(m: &Message) -> String {
    match &m.content {
        MessageContent::Text { text } => text.to_string(),
        MessageContent::Ref { reference } => format!("[attachment {reference}]"),
    }
}

/// The next message in the session the user's message went to that is not the user's.
async fn wait_reply(c: &Client, sent: &ConversationSent, wait: Duration) -> Option<Message> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let e = c.event_of("message.created", left).await?;
        let Ok(m) = serde_json::from_value::<Message>(e.data.get("message")?.clone()) else {
            continue;
        };
        if m.session_id == sent.session_id
            && m.role != MessageRole::User
            && m.seq.get() > sent.message.seq.get()
        {
            return Some(m);
        }
    }
}

fn task_line(t: &Task) -> String {
    let mut s = format!("{}  {}  {}", t.id, name_of(&t.state), t.title);
    if let Some(b) = &t.blocked {
        s += &format!(" ({}: {})", name_of(&b.reason), b.message);
    }
    s
}

async fn tasks(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let c = ctx.client().await?;
    match line.words.first().map(String::as_str) {
        None => {
            let chum_id = match line.value("chum") {
                Some(_) => Some(chum(&c, line).await?.id),
                None => None,
            };
            let states = (!line.on("all")).then(|| {
                vec![
                    TaskState::Queued,
                    TaskState::Ready,
                    TaskState::Running,
                    TaskState::WaitingInput,
                    TaskState::WaitingApproval,
                    TaskState::Blocked,
                ]
            });
            let tasks = c
                .call::<TaskListMethod>(TaskListParams { chum_id, states })
                .await?
                .tasks;
            if tasks.is_empty() {
                ctx.say("No tasks.")?;
            }
            for t in &tasks {
                ctx.say(task_line(t))?;
            }
            Ok(())
        }
        Some("show") => {
            let id: TaskId = parse(json!(line.word(1, "a task id")?), "the task id")?;
            let d = c.call::<TaskGet>(TaskRef { task_id: id }).await?;
            ctx.say(task_line(&d.task))?;
            if let Some(o) = &d.task.outcome {
                ctx.say(format!("  outcome: {}", o.summary))?;
            }
            for e in &d.timeline {
                ctx.say(format!("  {}  {}  {}", when(e.at), e.kind, e.summary))?;
            }
            Ok(())
        }
        Some("cancel") => {
            let id: TaskId = parse(json!(line.word(1, "a task id")?), "the task id")?;
            let t = c.call::<TaskCancel>(TaskRef { task_id: id }).await?;
            ctx.say(format!("Cancelled {}.", t.id))
        }
        Some(other) => Err(usage(format!("unknown tasks command {other}"))),
    }
}

async fn approve(ctx: &mut Ctx<'_>, line: &Line, mut env: Env) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let Some(id) = line.words.first() else {
        let chum_id = match line.value("chum") {
            Some(_) => Some(chum(&c, line).await?.id),
            None => None,
        };
        let pending = c
            .call::<ActionListMethod>(ActionListParams {
                chum_id,
                states: None,
            })
            .await?
            .actions;
        if pending.is_empty() {
            return ctx.say("Nothing is waiting for approval.");
        }
        for a in pending {
            ctx.say(format!(
                "{}  {}{}  task {}{}",
                a.id,
                a.tool,
                a.destination.map(|d| format!(" → {d}")).unwrap_or_default(),
                a.task_id,
                if a.tainted { "  [tainted]" } else { "" }
            ))?;
        }
        return Ok(());
    };
    let id: ActionId = parse(json!(id), "the action id")?;
    if line.on("deny") {
        let a = c.call::<ActionDeny>(ActionRef { action_id: id }).await?;
        return ctx.say(format!("Denied {}.", a.id));
    }
    // Show exactly what the approval covers, then bind it to that payload hash (§10.4, INV-03).
    let card = c
        .call::<ActionGet>(ActionRef {
            action_id: id.clone(),
        })
        .await?;
    let a = &card.action;
    ctx.say(format!(
        "Action {}: {} ({})",
        a.id,
        a.tool,
        name_of(&a.effect_class)
    ))?;
    if let Some(d) = &a.destination {
        ctx.say(format!("  destination: {d}"))?;
    }
    if let Some(acc) = &a.account {
        ctx.say(format!("  account: {acc}"))?;
    }
    ctx.say(format!("  task: {} ({})", card.task_title, a.task_id))?;
    ctx.say(format!(
        "  tainted: {}",
        if a.tainted {
            "yes, the session read untrusted content"
        } else {
            "no"
        }
    ))?;
    ctx.say(format!("  payload hash: {}", a.payload_hash))?;
    ctx.say(format!(
        "  payload: {}",
        serde_json::to_string_pretty(&card.preview).unwrap_or_default()
    ))?;
    if !line.on("yes") {
        write!(ctx.out, "Approve exactly this? [y/N] ")?;
        ctx.out.flush()?;
        let mut answer = String::new();
        env.input.read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            return ctx.say("Not approved.");
        }
    }
    let done = c
        .call::<ActionApprove>(ActionApproveParams {
            action_id: id,
            payload_hash: a.payload_hash.clone(),
        })
        .await?;
    let mut text = format!("Approved {}: {}", done.id, name_of(&done.state));
    if let Some(o) = &done.outcome {
        text += &format!(" ({o})");
    }
    ctx.say(text + ".")
}

async fn grants(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let c = ctx.client().await?;
    match line.words.first().map(String::as_str) {
        None => {
            let chum = chum(&c, line).await?;
            let grants = c
                .call::<GrantListMethod>(GrantListParams { chum_id: chum.id })
                .await?
                .grants;
            if grants.is_empty() {
                ctx.say("No grants.")?;
            }
            for g in grants {
                ctx.say(format!(
                    "{}  {}  {}  until {}  {}/day{}{}",
                    g.id,
                    g.tool,
                    name_of(&g.effect_ceiling),
                    when(g.expires_at),
                    g.daily_limit.get(),
                    g.constraints
                        .destinations
                        .map(|d| format!(
                            "  to {}",
                            d.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(", ")
                        ))
                        .unwrap_or_default(),
                    if g.allow_tainted {
                        "  (also when tainted)"
                    } else {
                        ""
                    }
                ))?;
            }
            Ok(())
        }
        Some("create") => {
            let chum = chum(&c, line).await?;
            let tool = line.value("tool").ok_or_else(|| usage("--tool is required"))?;
            let ceiling = line
                .value("ceiling")
                .ok_or_else(|| usage("--ceiling is required"))?;
            let dests = line.all("dest");
            let mut p = json!({"chumId": chum.id, "tool": tool, "effectCeiling": ceiling,
                "constraints": if dests.is_empty() { json!({}) } else { json!({"destinations": dests}) }});
            if let Some(days) = line.value("days") {
                let days: i64 = days.parse().map_err(|_| usage("--days takes a number"))?;
                let info = c.call::<RuntimeInfoMethod>(NoParams {}).await?;
                p["expiresAt"] = json!(info.now.get() + days * 86_400_000);
            }
            if let Some(n) = line.value("daily") {
                p["dailyLimit"] = json!(n.parse::<u64>().map_err(|_| usage("--daily takes a number"))?);
            }
            if line.on("allow-tainted") {
                p["allowTainted"] = json!(true);
            }
            let g = c.call::<GrantCreate>(parse(p, "the grant")?).await?;
            ctx.say(format!(
                "Granted {}: {} up to {}, {} a day, until {}.",
                g.id,
                g.tool,
                name_of(&g.effect_ceiling),
                g.daily_limit.get(),
                when(g.expires_at)
            ))
        }
        Some("revoke") => {
            let id: GrantId = parse(json!(line.word(1, "a grant id")?), "the grant id")?;
            let g = c.call::<GrantRevoke>(GrantRef { grant_id: id }).await?;
            ctx.say(format!("Revoked {}.", g.id))
        }
        Some(other) => Err(usage(format!("unknown grants command {other}"))),
    }
}

fn install_line(i: &ConnectorInstall) -> String {
    format!(
        "{}  {} {}  {}  {}",
        i.id,
        i.connector,
        i.version,
        name_of(&i.state),
        name_of(&i.trust_tier)
    )
}

async fn connectors(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let id = |i: usize| -> Result<ConnectorInstallId, CliError> {
        parse(json!(line.word(i, "a connector id")?), "the connector id")
    };
    let absolute = |p: &str| -> Result<String, CliError> {
        std::path::absolute(p)
            .map(|p| p.display().to_string())
            .map_err(|_| usage(format!("{p} is not a usable path")))
    };
    let i = match line.words.first().map(String::as_str) {
        None => {
            let all = c.call::<ConnectorListMethod>(NoParams {}).await?.connectors;
            if all.is_empty() {
                ctx.say("No connectors.")?;
            }
            for v in all {
                let mut text = install_line(&v.install);
                if v.connected {
                    text += &format!("  connected, {} tools", v.tools.len());
                }
                if let Some(e) = v.last_error {
                    text += &format!("  ({e})");
                }
                ctx.say(text)?;
            }
            return Ok(());
        }
        Some("install") => {
            let p = json!({"source": absolute(line.word(1, "a package directory")?)?,
                "trust": if line.on("untrusted") { "untrusted" } else { "pinned" }});
            c.call::<ConnectorInstallMethod>(parse(p, "the package")?).await?
        }
        Some("configure") => {
            let mut values = serde_json::Map::new();
            for kv in &line.words[2..] {
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| usage(format!("{kv} is not KEY=VALUE")))?;
                // Numbers, booleans and lists are written as JSON; anything else is text.
                let v = serde_json::from_str::<Value>(v).unwrap_or_else(|_| json!(v));
                values.insert(k.to_owned(), v);
            }
            c.call::<ConnectorConfigure>(ConnectorConfigureParams {
                connector_id: id(1)?,
                values,
                enabled_tools: None,
            })
            .await?
        }
        Some("enable") => {
            c.call::<ConnectorEnable>(ConnectorEnableParams {
                connector_id: id(1)?,
                allow_untrusted: line.on("allow-untrusted").then_some(true),
            })
            .await?
        }
        Some("disable") => {
            c.call::<ConnectorDisable>(ConnectorRef { connector_id: id(1)? })
                .await?
        }
        Some("remove") => {
            c.call::<ConnectorRemove>(ConnectorRef { connector_id: id(1)? })
                .await?
        }
        Some("update") => {
            let mut p =
                json!({"connectorId": id(1)?, "source": absolute(line.word(2, "a package directory")?)?});
            if let Some(h) = line.value("hash") {
                p["packageHash"] = json!(h);
            }
            match c.call::<ConnectorUpdate>(parse(p, "the update")?).await {
                Ok(i) => i,
                Err(e) => {
                    let hash = match &e {
                        ClientError::Rpc {
                            envelope: Some(env), ..
                        } => env
                            .details()
                            .and_then(|d| d.get("packageHash"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        _ => None,
                    };
                    return Err(match hash {
                        Some(h) => failed(format!(
                            "{e}\nTo accept exactly this package, run again with --hash {h}."
                        )),
                        None => e.into(),
                    });
                }
            }
        }
        Some("classify") => {
            let effect = match line.word(3, "an effect class or none")? {
                "none" => None,
                e => Some(parse::<EffectClass>(json!(e), "the effect class")?),
            };
            c.call::<ConnectorClassify>(ConnectorClassifyParams {
                connector_id: id(1)?,
                tool: parse(json!(line.word(2, "a tool")?), "the tool name")?,
                effect,
            })
            .await?
        }
        Some(other) => return Err(usage(format!("unknown connectors command {other}"))),
    };
    ctx.say(install_line(&i))
}

async fn skills(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let chum = chum(&c, line).await?;
    let Some(verb) = line.words.first().map(String::as_str) else {
        let skills = c
            .call::<SkillListMethod>(SkillListParams {
                chum_id: chum.id,
                name: None,
            })
            .await?
            .skills;
        if skills.is_empty() {
            ctx.say("No skills yet.")?;
        }
        for s in skills {
            ctx.say(format!(
                "{}@{}  {}  {}",
                s.name,
                s.version.get(),
                name_of(&s.status),
                s.meta.description
            ))?;
        }
        return Ok(());
    };
    let r: SkillRef = parse(
        json!({"chumId": chum.id, "name": line.word(1, "a skill name")?,
            "version": line.word(2, "a version")?.parse::<u64>().map_err(|_| usage("the version is a number"))?}),
        "the skill",
    )?;
    match verb {
        "show" => {
            let d = c.call::<SkillInspect>(r).await?;
            ctx.say(format!(
                "{}@{}  {}",
                d.skill.name,
                d.skill.version.get(),
                name_of(&d.skill.status)
            ))?;
            match d.skill.status {
                SkillStatus::Verified => ctx.say("Verified for unattended use.")?,
                SkillStatus::Retired => {}
                _ if d.readiness.ready => {
                    ctx.say("Fixture evidence is ready. Confirm to verify this skill.")?
                }
                _ => ctx.say(format!(
                    "Before it can be verified: {}.",
                    d.readiness.missing.join("; ")
                ))?,
            }
            ctx.say(d.instructions.to_string())
        }
        "check" => {
            let report = c.call::<SkillCheck>(r).await?;
            for case in &report.cases {
                ctx.say(format!(
                    "{}: {}",
                    case.case,
                    case.reason.as_deref().unwrap_or("passed")
                ))?;
            }
            if !report.passed {
                return Err(failed("Some fixture cases failed."));
            }
            Ok(())
        }
        "attest" => {
            c.call::<SkillFixtureAttest>(SkillFixtureAttestParams {
                skill: r,
                case: parse(json!(line.word(3, "a fixture case")?), "the fixture case")?,
                source: parse(
                    json!(line.word(4, "the real run's source label")?),
                    "the source label",
                )?,
            })
            .await?;
            ctx.say("Recorded your attestation for that fixture.")
        }
        "publish" => {
            let s = c.call::<SkillPublish>(r).await?;
            ctx.say(format!(
                "{}@{} is provisional and can run while you are present.",
                s.name,
                s.version.get()
            ))
        }
        "confirm" => {
            let s = c.call::<SkillConfirm>(r).await?;
            ctx.say(format!(
                "{}@{} is {}.",
                s.name,
                s.version.get(),
                name_of(&s.status)
            ))
        }
        "retire" => {
            let s = c.call::<SkillRetire>(r).await?;
            ctx.say(format!(
                "{}@{} is {}.",
                s.name,
                s.version.get(),
                name_of(&s.status)
            ))
        }
        other => Err(usage(format!("unknown skills command {other}"))),
    }
}

async fn usage_report(ctx: &mut Ctx<'_>, line: &Line) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let chum_id = match line.value("chum") {
        Some(_) => Some(chum(&c, line).await?.id),
        None => None,
    };
    let task_id = match line.value("task") {
        Some(t) => Some(parse(json!(t), "the task id")?),
        None => None,
    };
    let r = c
        .call::<RuntimeUsage>(UsageParams {
            chum_id,
            task_id,
            since: None,
        })
        .await?;
    let t = &r.totals;
    ctx.say(format!("Turns: {}", t.turns.get()))?;
    ctx.say(format!(
        "Tokens: {} (reasoning {}, cache reads {})",
        t.tokens.get(),
        t.reasoning_tokens.get(),
        t.cache_read_tokens.get()
    ))?;
    if !t.unmeasured.is_empty() {
        ctx.say(format!(
            "Not reported by the provider (unmeasured, not zero): {}",
            t.unmeasured.join(", ")
        ))?;
    }
    if t.estimated {
        ctx.say("Some figures are local estimates, not provider counts.")?;
    }
    if !r.groups.is_empty() {
        ctx.say(
            "By category, model and effort (tokens = uncached input + cache reads + cache writes + output; \
             reasoning is part of output):",
        )?;
    }
    for g in &r.groups {
        let mut line = format!(
            "  {} {} {}: {} turns ({} cold), {} tokens: uncached input {}, cache reads {}, cache writes {}, \
             output {} (reasoning {})",
            enum_text(&g.category),
            g.model_id,
            g.effort,
            g.turns.get(),
            g.cold_turns.get(),
            g.tokens.get(),
            metric_sum(&g.uncached_input),
            metric_sum(&g.cache_read),
            metric_sum(&g.cache_write),
            metric_sum(&g.output),
            metric_sum(&g.reasoning)
        );
        if !g.served_models.is_empty() {
            let served: Vec<&str> = g.served_models.iter().map(|m| m.as_str()).collect();
            line += &format!("; served as {}", served.join(", "));
        }
        ctx.say(line)?;
    }
    if let (Some(q), Some(at)) = (&r.quota, r.quota_reported_at) {
        let windows: Vec<String> = q
            .limits
            .iter()
            .flat_map(|l| {
                let name = l
                    .limit_name
                    .as_ref()
                    .map(|n| n.to_string())
                    .or_else(|| l.limit_id.as_ref().map(|n| n.to_string()))
                    .unwrap_or_else(|| "subscription".to_owned());
                [("primary", &l.primary), ("secondary", &l.secondary)]
                    .into_iter()
                    .filter_map(move |(which, w)| {
                        let w = w.as_ref()?;
                        let mut text = format!("{name} {which} {}% used", w.used_percent);
                        if let Some(m) = w.window_minutes {
                            text += &format!(" of a {}-minute window", m.get());
                        }
                        if let Some(reset) = w.resets_at {
                            text += &format!(", resets at {}", timestamp(reset));
                        }
                        Some(text)
                    })
            })
            .collect();
        ctx.say(format!(
            "Subscription quota as the provider reported it at {}: {}",
            timestamp(at),
            if windows.is_empty() {
                "no window figures".to_owned()
            } else {
                windows.join("; ")
            }
        ))?;
    } else {
        ctx.say("Subscription quota: not reported by the provider.")?;
    }
    ctx.say(
        "No price or savings figure is computed; subscription use is shown only as the provider reports it.",
    )
}

/// A summed counter, saying when some turns did not report it or estimated it (§15.2).
fn metric_sum(m: &MetricSum) -> String {
    let turns = m.provider_turns.get() + m.estimated_turns.get() + m.unavailable_turns.get();
    if m.unavailable_turns.get() == turns {
        return "unmeasured".into();
    }
    let mut text = m.value.get().to_string();
    if m.estimated_turns.get() > 0 {
        text += &format!(" (estimated in {} turns)", m.estimated_turns.get());
    }
    if m.unavailable_turns.get() > 0 {
        text += &format!(" (unmeasured in {} turns)", m.unavailable_turns.get());
    }
    text
}

fn enum_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Milliseconds since the epoch as an RFC 3339 instant.
fn timestamp(at: EpochMs) -> String {
    jiff::Timestamp::from_millisecond(at.get())
        .map(|t| t.to_string())
        .unwrap_or_else(|_| at.get().to_string())
}

/// How long `signin` waits for the user to approve: the code's own lifetime (ADR-0041).
const SIGN_IN_WAIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

async fn sign_in(ctx: &mut Ctx<'_>) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let started = c.call::<EngineSignInMethod>(NoParams {}).await?;
    ctx.say(format!(
        "Open {} in a browser, sign in to ChatGPT and enter the code {}.\nOnly continue if you started this sign-in.",
        started.verification_url, started.user_code
    ))?;
    let deadline = std::time::Instant::now() + SIGN_IN_WAIT;
    while std::time::Instant::now() < deadline {
        let h = c.call::<RuntimeHealth>(NoParams {}).await?;
        if h.checks
            .iter()
            .any(|check| check.name.as_str() == "auth" && check.status == HealthStatus::Ok)
        {
            return ctx.say("Signed in.");
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    Err(failed(
        "The sign-in code expired before it was used; run openchums signin again.",
    ))
}

async fn doctor(ctx: &mut Ctx<'_>) -> Result<(), CliError> {
    let c = ctx.client().await?;
    let h = c.call::<RuntimeHealth>(NoParams {}).await?;
    let mut failing = 0;
    for check in &h.checks {
        if check.status == HealthStatus::Fail {
            failing += 1;
        }
        ctx.say(format!(
            "{}: {} — {}",
            check.name,
            name_of(&check.status),
            check.detail
        ))?;
    }
    if failing > 0 {
        return Err(failed(format!("{failing} check(s) failed.")));
    }
    Ok(())
}
