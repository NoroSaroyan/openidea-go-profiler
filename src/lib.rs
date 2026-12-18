use base64::{Engine, engine::general_purpose::STANDARD};
use openidea_plugin::host::{self, Command, fs};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{Error, HttpRequest, Invocation, Plugin, Project, register_plugin};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod session;

const VIEW: &str = "profiler";

#[derive(Default)]
struct Profiler {
    scratch: Option<String>,
    session: Option<session::Session>,
}

register_plugin!(Profiler, views);

impl Plugin for Profiler {
    fn run_command(
        &mut self,
        _: &str,
        ctx: &Invocation,
        _: Option<&str>,
    ) -> Result<Option<String>, Error> {
        host::reveal_view(VIEW)?;
        let file = ctx
            .selected_paths()
            .into_iter()
            .next()
            .or_else(|| ctx.editor().map(|e| e.path()));
        if let Some(path) = file.filter(|path| path.ends_with(".go"))
            && let Some(root) = ctx.project().and_then(|project| project.root().ok())
        {
            let prefix = format!("{}/", root.replace('\\', "/").trim_end_matches('/'));
            if let Some(relative) = path.replace('\\', "/").strip_prefix(&prefix) {
                let package = relative
                    .rsplit_once('/')
                    .map_or(".".to_owned(), |(dir, _)| format!("./{dir}"));
                reply(json!({"package": package}))?;
            }
        }
        Ok(None)
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Launch {
        package: String,
        args: Vec<String>,
    },
    Poll,
    Snapshot {
        kind: String,
    },
    Stop,
    Analyze {
        package: String,
        kind: String,
    },
    Service {
        kind: String,
        port: u16,
        seconds: u32,
    },
    Test {
        kind: String,
        package: String,
        filter: String,
        benchmark: bool,
    },
    Source {
        path: String,
        line: u32,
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
        if text.len() > 8192 {
            return reply(json!({"error": "Shorten the package, arguments or filter."}));
        }
        let Ok(request) = serde_json::from_str(&text) else {
            return reply(json!({"error": "Check the profile type, port and capture settings."}));
        };
        if let Err(error) = self.handle_request(request, ctx) {
            let mut message = error.to_string();
            if matches!(error, Error::Denied(_)) {
                message.push_str(". Review Go Profiler permissions in Settings › Plugins.");
            }
            reply(json!({"error": message, "denied": matches!(error, Error::Denied(_))}))?;
        }
        Ok(())
    }
}

fn reply(message: serde_json::Value) -> Result<(), Error> {
    host::post_view_message(VIEW, &message.to_string())
}

impl Profiler {
    fn handle_request(&mut self, request: Request, ctx: &Invocation) -> Result<(), Error> {
        if matches!(
            request,
            Request::Poll | Request::Snapshot { .. } | Request::Stop
        ) && let Some(session) = &self.session
            && ctx.project().and_then(|p| p.root().ok()).as_ref() != Some(&session.root)
        {
            return reply(json!({"ended": true}));
        }
        let (name, data) = match request {
            Request::Permissions => return host::open_permissions(),
            Request::Launch { package, args } => {
                if self.session.is_some() {
                    return Err("Stop the running application first.".into());
                }
                let project = ctx.project().ok_or("Open a Go project first.")?;
                self.session = Some(session::launch(&project, &package, &args)?);
                return self.poll();
            }
            Request::Poll => return self.poll(),
            Request::Snapshot { kind } => {
                self.session
                    .as_mut()
                    .ok_or("Launch an application first.")?
                    .capture(&kind)?;
                return self.poll();
            }
            Request::Stop => {
                if let Some(session) = self.session.take() {
                    let stopped = session.stop();
                    reply(json!({"ended": true}))?;
                    return stopped;
                }
                return reply(json!({"ended": true}));
            }
            Request::Analyze { package, kind } => {
                let project = ctx.project().ok_or("Open a Go project first.")?;
                return analyze(&project, &package, &kind);
            }
            Request::Source { path, line } => {
                return open_source(
                    &ctx.project().ok_or("Open a Go project first.")?,
                    &path,
                    line,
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
                (format!("{kind}-{port}"), response.body)
            }
            Request::Test {
                kind,
                package,
                filter,
                benchmark,
            } => {
                let project = ctx.project().ok_or("Open a Go project first.")?;
                // One private, reusable scratch file per plugin instance. Never read a stale profile.
                if self.scratch.is_none() {
                    self.scratch = Some(format!("{}/capture-{}.pprof", fs::plugin_dir()?, nonce()));
                }
                let path = self.scratch.as_deref().unwrap();
                let command = test_command(&kind, &package, &filter, benchmark, path)?;
                fs::write_bytes(path, &[])?;
                let result = run_go(&project, &command, "Profiling Go tests")
                    .and_then(|_| fs::read_bytes(path));
                fs::write_bytes(path, &[])?;
                let mode = if benchmark { "bench" } else { "test" };
                (format!("{mode}-{kind}"), result?)
            }
        };
        send_profile(&name, &data)
    }

    fn poll(&mut self) -> Result<(), Error> {
        let Some(session) = self.session.as_mut() else {
            return reply(json!({"ended": true}));
        };
        match session.poll() {
            Ok(true) => self.session = None,
            Ok(false) => {}
            Err(error) => {
                self.session = None;
                reply(json!({"ended": true}))?;
                return Err(error);
            }
        }
        Ok(())
    }
}

fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn send_profile(name: &str, data: &[u8]) -> Result<(), Error> {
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
            json!({"name": format!("{name}.pprof"), "index": index, "count": count, "data": STANDARD.encode(bytes)}),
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
    let flag = match kind {
        "cpu" => "cpuprofile",
        "heap" => "memprofile",
        "block" => "blockprofile",
        "mutex" => "mutexprofile",
        _ => return Err("Choose CPU, memory, block or mutex for Go tests.".into()),
    };
    // Profiling normally leaves a compiled .test binary in the project. Discard it.
    let null = null_device(path);
    let mut cmd = Command::new("go")
        .args(["test", "-count=1", "-timeout=2m", "-o", null])
        .arg(&format!("-{flag}={path}"));
    let pattern = if filter.is_empty() { "." } else { filter };
    if benchmark {
        cmd = cmd.arg("-run=^$").arg(&format!("-bench={pattern}"));
    } else {
        cmd = cmd.arg(&format!("-run={pattern}"));
    }
    Ok(cmd.arg(&target))
}

fn analyze(project: &Project, package: &str, kind: &str) -> Result<(), Error> {
    let target = package_path(package)?;
    let dir = fs::plugin_dir()?;
    let command = match kind {
        "escape" => {
            Command::new("go").args(["build", "-o", null_device(&dir), "-gcflags=-m", &target])
        }
        "layout" => {
            let path = format!("{dir}/layout.go");
            fs::write_bytes(&path, include_bytes!("../tools/layout.go"))?;
            Command::new("go").args(["run", &path, &target])
        }
        _ => return Err("Choose escape analysis or struct layout.".into()),
    };
    let (stdout, stderr) = run_go(project, &command, "Analyzing Go package")?;
    let result = if kind == "layout" {
        serde_json::from_str(&stdout).map_err(|_| "Couldn't read the struct layout report.")?
    } else {
        json!(stderr)
    };
    reply(json!({"analysis": kind, "target": target, "result": result}))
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
        if stdout.len() + stderr.len() > 2 << 20 {
            return Err("Go produced over 2 MiB of output. Try a smaller package.".into());
        }
        if let Some(status) = output.status {
            if status != 0 {
                let log = stdout + &stderr;
                let tail = &log[log.ceil_char_boundary(log.len().saturating_sub(4096))..];
                return Err(
                    format!("go {} failed ({status}). {}", command.args[0], tail.trim()).into(),
                );
            }
            return Ok((stdout, stderr));
        }
    }
}

fn open_source(project: &Project, path: &str, line: u32) -> Result<(), Error> {
    let path = path.replace('\\', "/");
    if !path.ends_with(".go")
        || path.split('/').any(|p| p == "..")
        || path.chars().any(char::is_control)
        || line == 0
    {
        return Err("This frame has no Go source location.".into());
    }
    let root = project.root()?.replace('\\', "/");
    let prefix = format!("{}/", root.trim_end_matches('/'));
    let mut relative = path.strip_prefix(&prefix).unwrap_or(&path);
    if relative.starts_with('/') || relative.contains(':') {
        return Err("This source file is outside the open project.".into());
    }
    // -trimpath records module-relative source names instead of machine paths.
    if !project.exists(relative)? {
        let module = project.read_file("go.mod").unwrap_or_default();
        let name = module.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            if words.next()? == "module" {
                words.next()
            } else {
                None
            }
        });
        if let Some(name) = name {
            relative = relative
                .strip_prefix(&format!("{}/", name.trim_matches('"')))
                .unwrap_or(relative);
        }
    }
    if !project.exists(relative)? {
        return Err(
            "The sampled file isn’t in this project. Check the build and source revision.".into(),
        );
    }
    host::open_location(&format!("{prefix}{relative}"), line - 1, 0)
}

#[cfg(test)]
mod tests;
