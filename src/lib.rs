use base64::{Engine, engine::general_purpose::STANDARD};
use openidea_plugin::host::{self, Command, fs};
use openidea_plugin::views::{View, ViewEvent, Viewport, Views};
use openidea_plugin::{Error, HttpRequest, Invocation, Plugin, Project, register_plugin};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const VIEW: &str = "profiler";

#[derive(Default)]
struct Profiler {
    scratch: Option<String>,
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
        Ok(View::message("Open the Go Profiler tool window."))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        let ViewEvent::Message(text) = event else {
            return Ok(());
        };
        if view != VIEW || text.len() > 8192 {
            return Ok(());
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
        let (name, data) = match request {
            Request::Permissions => return host::open_permissions(),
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
                    let id = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    self.scratch = Some(format!("{}/capture-{id}.pprof", fs::plugin_dir()?));
                }
                let path = self.scratch.as_deref().unwrap();
                let command = test_command(&kind, &package, &filter, benchmark, path)?;
                fs::write_bytes(path, &[])?;
                let result = run_go(&project, &command).and_then(|_| fs::read_bytes(path));
                fs::write_bytes(path, &[])?;
                let mode = if benchmark { "bench" } else { "test" };
                (format!("{mode}-{kind}"), result?)
            }
        };
        if data.is_empty() {
            return Err("No profile was written. Check the package and test filter.".into());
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
}

fn service_url(kind: &str, port: u16, seconds: u32) -> Result<String, Error> {
    if port == 0 {
        return Err("Enter a port between 1 and 65535.".into());
    }
    let path = match kind {
        "cpu" if (1..=30).contains(&seconds) => format!("profile?seconds={seconds}"),
        "heap" | "allocs" | "goroutine" | "block" | "mutex" | "threadcreate" => kind.to_owned(),
        _ => return Err("Choose a supported profile and a CPU duration of 1–30 seconds.".into()),
    };
    Ok(format!("http://127.0.0.1:{port}/debug/pprof/{path}"))
}

fn test_command(
    kind: &str,
    package: &str,
    filter: &str,
    benchmark: bool,
    path: &str,
) -> Result<Command, Error> {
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
    let null = if path.starts_with('/') && !path.starts_with("//") {
        "/dev/null"
    } else {
        "NUL"
    };
    let mut cmd = Command::new("go")
        .args(["test", "-count=1", "-timeout=2m", "-o", null])
        .arg(&format!("-{flag}={path}"));
    let pattern = if filter.is_empty() { "." } else { filter };
    if benchmark {
        cmd = cmd.arg("-run=^$").arg(&format!("-bench={pattern}"));
    } else {
        cmd = cmd.arg(&format!("-run={pattern}"));
    }
    let target = if package == "." {
        ".".to_owned()
    } else {
        format!("./{package}")
    };
    Ok(cmd.arg(&target))
}

fn run_go(project: &Project, command: &Command) -> Result<(), Error> {
    let task = host::begin_task("Profiling Go tests", true);
    let child = host::start(command, Some(project))?;
    let start = Instant::now();
    let mut tail = String::new();
    loop {
        if task.is_cancelled() {
            child.kill()?;
            return Err(Error::Cancelled);
        }
        if start.elapsed() > Duration::from_secs(180) {
            child.kill()?;
            return Err("Go took over 3 minutes. Try a narrower filter.".into());
        }
        let output = child.wait(250)?;
        tail.push_str(&output.stdout);
        tail.push_str(&output.stderr);
        if tail.len() > 4096 {
            tail.drain(..tail.ceil_char_boundary(tail.len() - 4096));
        }
        if let Some(status) = output.status {
            if status != 0 {
                return Err(format!("go test failed ({status}). {}", tail.trim()).into());
            }
            return Ok(());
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
