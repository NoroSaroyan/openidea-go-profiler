use base64::{Engine, engine::general_purpose::STANDARD};
use openidea_plugin::host::{self, Command, fs};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{Error, HttpRequest, Invocation, Plugin, Project, register_plugin};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod analysis;
mod config;
mod editor;
mod history;
mod mcp;
mod profile;
mod rates;
mod session;
mod workload;

const VIEW: &str = "profiler";
const IMPORT_CHUNK: usize = 256 << 10;

struct Upload {
    name: String,
    count: usize,
    bytes: Vec<u8>,
    updated: Instant,
}

#[derive(Default)]
struct Profiler {
    scratch: Option<String>,
    analysis: analysis::Analyzer,
    hovers: editor::FunctionHovers,
    sessions: BTreeMap<String, session::Session>,
    uploads: BTreeMap<(String, Option<u64>), Upload>,
}

register_plugin!(Profiler, views, providers, language_features, hover, mcp);

impl Plugin for Profiler {
    fn activate(&mut self, ctx: &openidea_plugin::Context) -> Result<(), Error> {
        self.analysis.process_granted = ctx.has("process:go");
        if ctx.has("events") {
            host::subscribe(openidea_plugin::EventKind::ProjectClosed)?;
            analysis::subscribe()?;
        }
        if ctx.has("events") && ctx.has("project.read") && ctx.has("editor.read") {
            host::subscribe_paths_with_options(
                "document-changed",
                &openidea_plugin::SubscriptionOptions::new(["**/*.go"]).with_debounce_ms(100),
            )?;
        }
        Ok(())
    }

    fn handle_events(&mut self, events: &[openidea_plugin::Event], _: &Invocation) {
        for event in events {
            if let openidea_plugin::Event::ProjectClosed(root) = event {
                // One instance serves all projects. Dropping each matching session
                // stops its process and clears unread captures without a final poll.
                self.sessions.retain(|_, run| run.root != *root);
                self.cancel_imports(root);
                self.analysis.project_closed(root);
                self.hovers.project_closed(root);
            }
        }
        if events.iter().any(|e| {
            matches!(
                e,
                openidea_plugin::Event::FileSaved(_) | openidea_plugin::Event::DocumentChanged(_)
            )
        }) {
            self.hovers.clear();
            let _ = host::clear_decorations("go-metrics");
            let _ = host::clear_decorations("go-finding");
        }
        self.analysis.handle_events(events);
    }

    fn run_command(
        &mut self,
        command: &str,
        ctx: &Invocation,
        argument: Option<&str>,
    ) -> Result<Option<String>, Error> {
        host::reveal_view(VIEW)?;
        if command == "leaks" {
            reply(json!({"tool":"leaks"}))?;
            return Ok(None);
        }
        if command == "from-console" {
            let input: serde_json::Value = serde_json::from_str(argument.unwrap_or("{}"))
                .map_err(|_| "Cannot read the Run console configuration.")?;
            let config = input["configId"]
                .as_str()
                .filter(|id| !id.is_empty() && input["kind"] == "go");
            reply(json!({"consoleConfig":config.unwrap_or_default()}))?;
            return Ok(None);
        }
        if command == "profile"
            && let Some(arg) = argument
        {
            editor::select(ctx, arg)?;
            return Ok(None);
        }
        if let Some(root) = ctx.project().and_then(|p| p.root().ok())
            && let Some(package) = config::selected(ctx, &root)
        {
            reply(json!({"package": package, "file": config::selected_file(ctx, &root)}))?;
        }
        Ok(None)
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Poll {
    restore: bool,
    capture: Option<u64>,
    // Live session IDs and console positions already displayed in this view.
    known: Option<BTreeMap<String, u64>>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Discover,
    Launch {
        package: String,
        args: Vec<String>,
        config: Option<String>,
        #[serde(default, rename = "skipDotenv")]
        skip_dotenv: bool,
    },
    Poll(Poll),
    Snapshot {
        kind: String,
        session: Option<String>,
        known: Option<BTreeMap<String, u64>>,
    },
    Stop {
        session: Option<String>,
    },
    Settings,
    History,
    Reopen {
        id: String,
    },
    Hide {
        id: String,
    },
    Purge,
    Import {
        name: String,
        index: usize,
        count: usize,
        data: String,
    },
    Analyze(analysis::Options),
    Inspect(analysis::Settings),
    Apply {
        report: String,
        rows: Vec<usize>,
    },
    Service {
        kind: String,
        port: u16,
        seconds: u32,
    },
    Test(workload::Workload),
    Clear,
    Annotate {
        items: Vec<editor::Mark>,
    },
    Source {
        path: String,
        line: u32,
        column: Option<u32>,
        hint: Option<String>,
        revision: Option<u32>,
        symbol: Option<String>,
    },
    Permissions,
}

impl Views for Profiler {
    fn render(&mut self, _: &str, _: Option<Viewport>, _: &Invocation) -> Result<View, Error> {
        Ok(View::message("Open the Go Optimization tool window."))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        let ViewEvent::Message(text) = event else {
            return Ok(());
        };
        if view != VIEW {
            return Ok(());
        }
        if text.len() > 400_000 {
            return reply(json!({"error": "Shorten the package, arguments or filter."}));
        }
        let Ok(mut input) = serde_json::from_str::<serde_json::Value>(&text) else {
            return reply(json!({"error":"Invalid request."}));
        };
        let token = input
            .as_object_mut()
            .and_then(|v| v.remove("token"))
            .and_then(|v| v.as_u64());
        with_reply_token(token, || self.dispatch(input, text.len(), ctx))
    }
}

// The host serializes plugin calls. A poll can finish a capture requested by
// an earlier invocation; only its result belongs to that original request.
thread_local! { static REPLY_TOKEN:std::cell::Cell<Option<u64>>=const{std::cell::Cell::new(None)}; }

fn with_reply_token(
    token: Option<u64>,
    send: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let previous = REPLY_TOKEN.replace(token);
    let result = send();
    REPLY_TOKEN.set(previous);
    result
}

impl Profiler {
    fn dispatch(
        &mut self,
        input: serde_json::Value,
        len: usize,
        ctx: &Invocation,
    ) -> Result<(), Error> {
        let Ok(request) = serde_json::from_value(input) else {
            return reply(json!({"error": "Check the profile type, port and capture settings."}));
        };
        if !matches!(request, Request::Import { .. } | Request::Annotate { .. }) && len > 8192 {
            return reply(json!({"error":"Shorten the package, arguments or filter."}));
        }
        let discovery = matches!(request, Request::Discover);
        let background = match request {
            Request::Import { .. } => Some("import"),
            Request::History | Request::Hide { .. } | Request::Purge => Some("history"),
            Request::Annotate { .. } | Request::Clear => Some("editor"),
            _ => None,
        };
        if let Err(error) = self.handle_request(request, ctx) {
            let mut message = error.to_string();
            if matches!(error, Error::Denied(_)) {
                message.push_str(". Review Go Profiler permissions in Settings › Plugins.");
            }
            reply(
                json!({"error": message, "denied": matches!(error, Error::Denied(_)), "discovery": discovery,"background":background}),
            )?;
        }
        Ok(())
    }
}

fn reply(mut message: serde_json::Value) -> Result<(), Error> {
    if let Some(token) = REPLY_TOKEN.get() {
        message["token"] = json!(token);
    }
    host::post_view_message(VIEW, &message.to_string())
}

impl Profiler {
    fn cancel_imports(&mut self, root: &str) {
        self.uploads.retain(|(owner, _), _| owner != root);
    }

    fn handle_request(&mut self, request: Request, ctx: &Invocation) -> Result<(), Error> {
        let project_root = || ctx.project().ok_or("Open a Go project first.")?.root();
        let (name, data) = match request {
            Request::Permissions => return host::open_permissions(),
            Request::Discover => return config::discover(ctx),
            Request::Launch {
                package,
                args,
                config,
                skip_dotenv,
            } => {
                let project = ctx.project().ok_or("Open a Go project first.")?;
                let launch = config::resolve(&project, &package, config, args, skip_dotenv)?;
                let id = self.start(&project, launch, false)?;
                return self.poll(&project.root()?, Some(&id), Poll::default());
            }
            Request::Poll(poll) => {
                return match project_root() {
                    Ok(root) => self.poll(&root, None, poll),
                    Err(_) => {
                        host::remove_context("running");
                        let _ = host::set_view_badge(VIEW, None);
                        reply(json!({"ended":true}))
                    }
                };
            }
            Request::Snapshot {
                kind,
                session,
                known,
            } => {
                let root = project_root()?;
                let id = self.run_id(&root, session.as_deref())?;
                let run = self.sessions.get_mut(&id).unwrap();
                let capture = REPLY_TOKEN.get();
                run.capture(&kind, capture)?;
                let poll = Poll {
                    capture,
                    known,
                    restore: false,
                };
                return self.poll(&root, Some(&id), poll);
            }
            Request::Stop { session } => {
                let root = project_root()?;
                let id = self.run_id(&root, session.as_deref())?;
                let stopped = self.sessions.remove(&id).unwrap().stop();
                self.badge(&root);
                reply(json!({"ended":true,"session":id}))?;
                return stopped;
            }
            Request::Settings => return host::open_settings(None),
            Request::History => return history_reply(&project_root()?),
            Request::Reopen { id } => {
                let (entry, data) = history::get(&project_root()?, &id)?;
                return send_profile(&entry.name, &data, None, Some(&entry), None);
            }
            Request::Hide { id } => {
                let root = project_root()?;
                history::hide(&root, &id)?;
                return history_reply(&root);
            }
            Request::Purge => {
                let root = project_root()?;
                self.cancel_imports(&root);
                history::clear(&root)?;
                return history_reply(&root);
            }
            Request::Import {
                name,
                index,
                count,
                data,
            } => {
                let root = project_root()?;
                // A filename and chunk count cannot distinguish two windows'
                // copies of cpu.pprof. A bad chunk invalidates only its transfer.
                let key = (root.clone(), REPLY_TOKEN.get());
                self.uploads
                    .retain(|_, u| u.updated.elapsed() < Duration::from_secs(50));
                let upload = self.uploads.remove(&key);
                if !history::enabled() || !(1..=64).contains(&count) || index >= count {
                    return Err("Invalid history transfer.".into());
                }
                let mut bytes = match (index, upload) {
                    (0, None) => {
                        // Reserve space for whole transfers so later chunks never
                        // displace an in-progress import from another project.
                        let reserved = self.uploads.values().map(|u| u.count).sum::<usize>();
                        if count > 1 && (reserved + count) * IMPORT_CHUNK > 32 << 20 {
                            return Err("Other profiles are still saving. Import this file again in a minute.".into());
                        }
                        Vec::new()
                    }
                    (_, Some(u)) if u.name == name && u.count == count => u.bytes,
                    _ => return Err("Import interrupted.".into()),
                };
                let part = STANDARD.decode(data).map_err(|_| "Invalid import bytes.")?;
                if bytes.len() != index * IMPORT_CHUNK
                    || part.is_empty()
                    || part.len() > IMPORT_CHUNK
                    || (index + 1 < count && part.len() != IMPORT_CHUNK)
                {
                    return Err("Import interrupted.".into());
                }
                bytes.extend(part);
                if index + 1 == count {
                    profile::check_transfer(&bytes)?;
                    let entry = history::save(&root, &name, None, &bytes)?;
                    reply(json!({"imported":entry}))?;
                } else {
                    self.uploads.insert(
                        key,
                        Upload {
                            name,
                            count,
                            bytes,
                            updated: Instant::now(),
                        },
                    );
                }
                return Ok(());
            }
            Request::Analyze(options) => {
                return self
                    .analysis
                    .run(&ctx.project().ok_or("Open a Go project first.")?, options);
            }
            Request::Inspect(settings) => {
                return self
                    .analysis
                    .configure(&ctx.project().ok_or("Open a Go project first.")?, settings);
            }
            Request::Apply { report, rows } => {
                return self.analysis.apply(
                    &ctx.project().ok_or("Open a Go project first.")?,
                    &report,
                    &rows,
                );
            }
            Request::Clear => {
                self.hovers.clear();
                host::clear_decorations("go-metrics")?;
                return host::clear_decorations("go-finding");
            }
            Request::Annotate { items } => {
                return editor::annotate(
                    &ctx.project().ok_or("Open a Go project first.")?,
                    items,
                    &mut self.hovers,
                );
            }
            Request::Source {
                path,
                line,
                column,
                hint,
                revision,
                symbol,
            } => {
                return open_source(
                    &ctx.project().ok_or("Open a Go project first.")?,
                    &path,
                    line,
                    column,
                    hint,
                    revision,
                    symbol,
                );
            }
            Request::Service {
                kind,
                port,
                seconds,
            } => {
                let url = service_url(&kind, port, seconds)?;
                let task = host::begin_task("Capturing Go profile", true);
                let mut req = HttpRequest::get(&url);
                req.timeout_ms = Some(40_000);
                let response = host::fetch(&req)?;
                if task.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                if response.status != 200 {
                    return Err(format!(
                        "pprof returned HTTP {}. Check the port and profile type.",
                        response.status
                    )
                    .into());
                }
                if kind == "goroutinedump" {
                    return send_dump(&response.body, None);
                }
                profile::check_transfer(&response.body)?;
                (format!("{kind}-{port}"), response.body)
            }
            Request::Test(request) => {
                return request.run(
                    &ctx.project().ok_or("Open a Go project first.")?,
                    &mut self.scratch,
                );
            }
        };
        match project_root() {
            Ok(root) => deliver(&root, &name, &data, None, None),
            Err(_) => send_profile(&format!("{name}.pprof"), &data, None, None, None),
        }
    }

    fn start(
        &mut self,
        project: &Project,
        launch: config::Launch,
        agent: bool,
    ) -> Result<String, Error> {
        let root = project.root()?;
        if self.sessions.len() >= 8 {
            return Err("Stop a running application first. Up to eight runs can be active.".into());
        }
        if !launch.parallel
            && self
                .sessions
                .values()
                .any(|s| s.root == root && s.key == launch.key)
        {
            return Err("This configuration is already running. Stop it or enable parallel runs in the configuration.".into());
        }
        let mut run = session::launch(project, launch)?;
        run.agent = agent;
        let id = run.id.clone();
        self.sessions.insert(id.clone(), run);
        self.badge(&root);
        Ok(id)
    }

    fn run_id(&self, root: &str, id: Option<&str>) -> Result<String, Error> {
        let mut runs = self
            .sessions
            .values()
            .filter(|s| s.root == root && id.is_none_or(|id| id == s.id));
        let run = runs
            .next()
            .ok_or("This run is no longer active in this project.")?;
        if runs.next().is_some() {
            return Err("Select the running application first.".into());
        }
        Ok(run.id.clone())
    }

    fn badge(&self, root: &str) {
        let mut runs = self.sessions.values().filter(|s| s.root == root);
        let badge = if runs.clone().any(|s| s.recording) {
            Some("REC")
        } else if runs.next().is_some() {
            Some("●")
        } else {
            None
        };
        // OpenIDEA takes plain text on the dock. Its toolbar slots can switch
        // SVGs without unloading the tool window or losing the user's tabs.
        let _ = host::set_context("running", badge.is_some());
        let _ = host::set_view_badge(VIEW, badge);
    }

    fn poll(&mut self, root: &str, only: Option<&str>, poll: Poll) -> Result<(), Error> {
        let ids: Vec<_> = self
            .sessions
            .values()
            .filter(|s| s.root == root && only.is_none_or(|id| id == s.id))
            .map(|s| s.id.clone())
            .collect();
        if ids.is_empty() {
            self.badge(root);
            return reply(json!({"ended":true}));
        }
        // Stops and final output chunks may have gone to a different window.
        // A single-session snapshot cannot tell us which other runs ended.
        if only.is_none()
            && let Some(known) = &poll.known
        {
            for id in known.keys().filter(|id| !ids.contains(id)).take(8) {
                reply(json!({"ended":true,"session":id}))?;
            }
        }
        for id in ids {
            let restore = poll.restore
                || poll.known.as_ref().is_some_and(|known| {
                    known.get(&id).copied().unwrap_or(0) != self.sessions[&id].output_position
                });
            if self.sessions[&id].agent_capture {
                if let Some(error) = self.advance_agent(root, &id, restore)? {
                    reply(json!({"error":error,"session":id}))?;
                }
                continue;
            }
            let run = self.sessions.get_mut(&id).unwrap();
            let token = run.capture_token.map(|(t, _)| t);
            let update = run.poll(restore, poll.capture);
            if !matches!(&update, Ok(u) if !u.ended) {
                self.sessions.remove(&id);
            }
            if let Ok(update) = &update {
                reply(json!({"live":update.live}))?;
            } else {
                reply(json!({"ended":true,"session":id}))?;
            }
            if token.is_some() && token != poll.capture {
                continue;
            }
            with_reply_token(token.or(REPLY_TOKEN.get()), || {
                let result = update.and_then(|update| {
                    if let Some(error) = update.error {
                        return Err(Error::Failed(error));
                    }
                    if let Some(data) = update.dump {
                        return send_dump(&data, Some(&id));
                    }
                    if let Some((name, data)) = update.profile {
                        return deliver(root, &name, &data, Some(&id), None);
                    }
                    Ok(())
                });
                result.or_else(|e| reply(json!({"error":e.to_string(),"session":id})))
            })?;
        }
        self.badge(root);
        Ok(())
    }
}

fn history_reply(root: &str) -> Result<(), Error> {
    let enabled = history::enabled();
    let entries =
        history::list(root).or_else(|e| if !enabled { Ok(Vec::new()) } else { Err(e) })?;
    reply(json!({"history":entries,"retaining":enabled}))
}

// Dumps can include arguments. Keep them out of binary profile retention,
// MCP results and error messages, including for running services.
fn send_dump(bytes: &[u8], session: Option<&str>) -> Result<(), Error> {
    if bytes.len() > 2 << 20 {
        return Err("Goroutine dump exceeds 2 MiB. Use a binary goroutine profile.".into());
    }
    let invalid = "Expected a UTF-8 goroutine dump. Check the Go pprof endpoint.";
    let dump = std::str::from_utf8(bytes).map_err(|_| invalid)?;
    if !dump.starts_with("goroutine ")
        || dump
            .bytes()
            .any(|b| b.is_ascii_control() && !matches!(b, b'\t' | b'\r' | b'\n'))
    {
        return Err(invalid.into());
    }
    reply(json!({"dump":dump, "session":session}))
}

fn deliver(
    root: &str,
    name: &str,
    data: &[u8],
    session: Option<&str>,
    workload: Option<&serde_json::Value>,
) -> Result<(), Error> {
    let name = format!("{name}.pprof");
    let entry = if history::enabled() {
        match history::save(root, &name, session, data) {
            Ok(item) => Some(item),
            Err(e) => {
                reply(json!({"historyWarning":e.to_string()}))?;
                None
            }
        }
    } else {
        None
    };
    send_profile(&name, data, session, entry.as_ref(), workload)
}

fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn send_profile(
    name: &str,
    data: &[u8],
    session: Option<&str>,
    entry: Option<&history::Entry>,
    workload: Option<&serde_json::Value>,
) -> Result<(), Error> {
    if data.is_empty() {
        return Err("No profile was written. Check the package and test filter.".into());
    }
    if data.len() > 16 << 20 {
        return Err("Profile exceeds 16 MiB. Try a shorter capture.".into());
    }
    // Keep each message below the bridge's 8 MiB limit, including base64 and JSON.
    let chunks = data.chunks(1024 * 1024);
    let count = chunks.len();
    for (index, bytes) in chunks.enumerate() {
        reply(
            json!({"name": name, "workload":if index+1==count {workload}else{None},"session":session,"entry":entry,"index": index, "count": count, "data": STANDARD.encode(bytes)}),
        )?;
    }
    Ok(())
}

fn service_url(kind: &str, port: u16, seconds: u32) -> Result<String, Error> {
    if port == 0 {
        return Err("Enter a port between 1 and 65535.".into());
    }
    let path = match kind {
        "cpu" if (1..=30).contains(&seconds) => format!("profile?seconds={seconds}"),
        "heapgc" => "heap?gc=1".to_owned(),
        "goroutinedump" => "goroutine?debug=2".to_owned(),
        "heap" | "allocs" | "goroutine" | "goroutineleak" | "block" | "mutex" | "threadcreate" => {
            kind.to_owned()
        }
        _ => return Err("Choose a supported profile and a CPU duration of 1–30 seconds.".into()),
    };
    Ok(format!("http://127.0.0.1:{port}/debug/pprof/{path}"))
}

fn package_path(package: &str) -> Result<String, Error> {
    let package = package.strip_prefix("./").unwrap_or(package);
    if package.len() > 512
        || (package != "."
            && package.split('/').any(|part| {
                part.is_empty()
                    || part.starts_with('.')
                    || part.contains("...")
                    || !part
                        .chars()
                        .all(|c| c.is_alphanumeric() || "_-.".contains(c))
            }))
    {
        return Err("Enter one package inside the project, such as . or ./internal/store.".into());
    }
    Ok(if package == "." {
        ".".to_owned()
    } else {
        format!("./{package}")
    })
}

fn null_device(path: &str) -> &'static str {
    if path.starts_with('/') && !path.starts_with("//") {
        "/dev/null"
    } else {
        "NUL"
    }
}

fn test_flag(kind: &str) -> Result<&'static str, Error> {
    Ok(match kind {
        "cpu" => "cpuprofile",
        "heap" => "memprofile",
        "block" => "blockprofile",
        "mutex" => "mutexprofile",
        _ => return Err("Choose CPU, memory, block or mutex for Go tests.".into()),
    })
}

fn test_command(
    kind: &str,
    package: &str,
    filter: &str,
    benchmark: bool,
    path: &str,
) -> Result<Command, Error> {
    let target = package_path(package)?;
    if filter.len() > 512 || filter.chars().any(char::is_control) {
        return Err("Use a single-line Go test expression of up to 512 bytes.".into());
    }
    let flag = test_flag(kind)?;
    // Profiling normally leaves a compiled .test binary in the project. Discard it.
    let null = null_device(path);
    let mut cmd = Command::new("go")
        .args(["test", "-json", "-count=1", "-timeout=2m", "-o", null])
        .arg(&format!("-{flag}={path}"));
    let pattern = if filter.is_empty() { "." } else { filter };
    if benchmark {
        cmd = cmd.arg("-run=^$").arg(&format!("-bench={pattern}"));
    } else {
        cmd = cmd.arg(&format!("-run={pattern}"));
    }
    Ok(cmd.arg(&target))
}

// Go exits successfully and writes a real profile even when no work ran.
// Benchmark success is reported as a measurement line, not a Test pass.
fn verify_workload(log: &str, benchmark: bool, filter: &str) -> Result<(), Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Event {
        action: String,
        #[serde(default)]
        test: String,
        #[serde(default)]
        output: String,
    }
    let mut skipped = false;
    let mut matched = false;
    let depth = filter.split('/').count();
    let mut pending_benchmark = None;
    for line in log.lines() {
        let prefix_for = pending_benchmark.take();
        let Ok(ev) = serde_json::from_str::<Event>(line) else {
            continue;
        };
        if ev.test.is_empty() {
            continue;
        }
        if ev.action == "skip" {
            skipped = true;
        }
        if benchmark {
            if ev.action != "output" {
                continue;
            }
            let mut fields = ev.output.split_whitespace();
            if prefix_for.as_ref() != Some(&ev.test) {
                if !fields.next().is_some_and(|s| s.starts_with("Benchmark")) {
                    continue;
                }
                // test2json can flush the benchmark name and tab before Go
                // writes the iteration count. Only the next event may finish it.
                if ev.output.ends_with('\t') {
                    pending_benchmark = Some(ev.test);
                    continue;
                }
            }
            if fields
                .next()
                .is_some_and(|s| s.parse::<u64>().is_ok_and(|n| n > 0))
            {
                matched = true;
            }
        } else if ev.action == "pass" && ev.test.split('/').count() >= depth {
            matched = true;
        }
    }
    if matched {
        return Ok(());
    }
    let kind = if benchmark { "benchmarks" } else { "tests" };
    let reason = if skipped {
        "The matching workload was skipped."
    } else {
        "Check the package and filter."
    };
    Err(format!("No {kind} ran to completion. {reason} No profile was opened.").into())
}

fn run_go(project: &Project, command: &Command, title: &str) -> Result<(String, String), Error> {
    let task = host::begin_task(title, true);
    let child = host::start_stream(
        command,
        Some(project),
        Some(host::ProcessOptions::default()),
    )?;
    let start = Instant::now();
    let (mut stdout, mut stderr) = (String::new(), String::new());
    loop {
        if task.is_cancelled() {
            child.kill()?;
            return Err(Error::Cancelled);
        }
        if start.elapsed() > Duration::from_secs(180) {
            child.kill()?;
            return Err(
                "Go took over 3 minutes. Try a smaller package or a narrower filter.".into(),
            );
        }
        let output = child.wait(250)?;
        stdout.push_str(&output.stdout);
        stderr.push_str(&output.stderr);
        if stdout.len() + stderr.len() > 5 << 20 {
            child.kill()?;
            return Err("Go produced over 5 MiB of output. Try a smaller package.".into());
        }
        if let Some(status) = output.status {
            if status != 0 {
                let log = stdout + &stderr;
                let tail = &log[log.ceil_char_boundary(log.len().saturating_sub(4096))..];
                return Err(format!("go failed ({status}). {}", tail.trim()).into());
            }
            return Ok((stdout, stderr));
        }
    }
}

fn open_source(
    project: &Project,
    path: &str,
    line: u32,
    column: Option<u32>,
    hint: Option<String>,
    revision: Option<u32>,
    symbol: Option<String>,
) -> Result<(), Error> {
    if line == 0 {
        return Err("This frame has no Go source location.".into());
    }
    let sources = editor::Sources::new(project)?;
    let relative = sources.resolve(project, path)?;
    if let Some(symbol) = symbol {
        sources.check_frame(project, &relative, line, &symbol)?;
    }
    if let Some(expected) = revision {
        let bytes = project.read_bytes(&relative)?;
        if crc32fast::hash(&bytes) != expected || !editor::is_saved(project, &relative, &bytes) {
            return Err(
                "The source changed. Save it and rerun escape analysis before navigating.".into(),
            );
        }
    }
    let full = format!("{}/{}", project.root()?.trim_end_matches('/'), relative);
    let mut at = 0;
    if let Some(column) = column {
        let text = project.read_file(&relative)?;
        let content = text.lines().nth((line - 1) as usize).unwrap_or_default();
        let byte = (column.saturating_sub(1) as usize).min(content.len());
        at = content[..content.floor_char_boundary(byte)]
            .encode_utf16()
            .count() as u32;
        if let Some(hint) = hint {
            use openidea_plugin::{Decoration, Position, Range};
            let start = Position::new(line - 1, at);
            let end = Position::new(line - 1, content.encode_utf16().count() as u32);
            let item = Decoration {
                range: Range::new(start, end),
                style: "highlight".into(),
                hover: Some(hint.chars().take(1000).collect()),
                after: None,
            };
            let _ = host::clear_decorations("go-finding");
            let _ = host::set_decorations(&full, "go-finding", &[item]);
        }
    }
    host::open_location(&full, line - 1, at)
}

#[cfg(test)]
mod tests;
