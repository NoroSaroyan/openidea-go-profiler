use super::{nonce, package_path, reply, send_profile};
use openidea_plugin::host::{self, Child, Command, fs};
use openidea_plugin::{Error, Project};
use serde::Deserialize;
use serde_json::json;

pub struct Session {
    pub root: String,
    child: Child,
    target: String,
    base: String,
    sequence: u32,
    waiting: Option<String>,
    badge: Option<&'static str>,
}

// Only the IDE chooses file paths. The process can acknowledge a command, but
// cannot tell the plugin to open another file.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    #[serde(rename = "PID")]
    pid: u32,
    #[serde(rename = "CPU")]
    cpu: f64,
    heap: u64,
    goroutines: u32,
    recording: bool,
    sequence: u32,
    error: String,
}

pub fn launch(project: &Project, package: &str, args: &[String]) -> Result<Session, Error> {
    let target = package_path(package)?;
    if target.ends_with(".go") || args.len() > 64 || args.iter().any(|a| a.contains('\0')) {
        return Err("Choose a main package directory and up to 64 arguments.".into());
    }
    let root = project.root()?;
    let dir = fs::plugin_dir()?;
    let base = format!("{dir}/session-{}", nonce());
    let mut files = serde_json::Map::new();
    for (name, code) in [
        ("live.go", include_str!("../tools/live.go")),
        ("cpu_unix.go", include_str!("../tools/cpu_unix.go")),
        ("cpu_windows.go", include_str!("../tools/cpu_windows.go")),
    ] {
        let overlay_path = format!("{target}/zz_openidea_profiler_{name}");
        if project.exists(&overlay_path)? {
            return Err(
                format!("An existing file conflicts with the profiler: {overlay_path}").into(),
            );
        }
        let path = format!("{dir}/{name}");
        fs::write_bytes(&path, code.as_bytes())?;
        files.insert(overlay_path, json!(path));
    }
    let overlay = format!("{base}.json");
    fs::write_bytes(&overlay, json!({"Replace": files}).to_string().as_bytes())?;
    let mut command = Command::new("go")
        .args(["run", &format!("-overlay={overlay}"), &target])
        .env("OPENIDEA_GO_PROFILER_SESSION", &base);
    for arg in args {
        command = command.arg(arg);
    }
    let child = host::start(&command, Some(project))?;
    child.close_stdin()?;
    Ok(Session {
        root,
        child,
        target,
        base,
        sequence: 0,
        waiting: None,
        badge: None,
    })
}

impl Session {
    pub fn capture(&mut self, kind: &str) -> Result<(), Error> {
        if self.waiting.is_some() {
            return Err("Wait for the current capture to finish.".into());
        }
        if !matches!(
            kind,
            "record"
                | "finish"
                | "heap"
                | "heapgc"
                | "allocs"
                | "goroutine"
                | "goroutineleak"
                | "mutex"
                | "block"
                | "threadcreate"
        ) {
            return Err("Unknown Go capture type.".into());
        }
        fs::write_bytes(&format!("{}.cmd", self.base), kind.as_bytes())?;
        self.waiting = Some(kind.to_owned());
        Ok(())
    }

    pub fn poll(&mut self) -> Result<bool, Error> {
        let chunk = self.child.poll(128 << 10)?;
        let path = format!("{}.state", self.base);
        let state: Option<State> = match fs::read_range(&path, 0, 8192) {
            Ok(data) => Some(
                serde_json::from_slice(&data.data).map_err(|_| "Invalid application metrics.")?,
            ),
            Err(Error::NotFound(_)) => None,
            Err(err) => return Err(err),
        };
        let mut result = None;
        let badge = if state.as_ref().is_some_and(|s| s.recording) {
            "REC"
        } else {
            "RUN"
        };
        if self.badge != Some(badge) && chunk.status.is_none() {
            self.badge = Some(badge);
            let _ = host::set_view_badge(super::VIEW, self.badge);
        }
        if let Some(s) = &state
            && s.sequence > self.sequence
        {
            self.sequence = s.sequence;
            result = self.waiting.take();
        }
        reply(json!({"live": {
            "target": self.target, "output": chunk.stdout + &chunk.stderr,
            "exit": chunk.status, "waiting": self.waiting.is_some(),
            "stats": state.as_ref().map(|s| json!({"pid": s.pid, "cpu": s.cpu, "heap": s.heap,
                "goroutines": s.goroutines, "recording": s.recording})),
        }}))?;
        if let (Some(kind), Some(s)) = (result, state) {
            if !s.error.is_empty() {
                reply(json!({"error": s.error}))?;
            } else if kind != "record" {
                let (name, suffix) = if kind == "finish" {
                    ("cpu", "cpu")
                } else {
                    (kind.as_str(), "snapshot")
                };
                let path = format!("{}.{suffix}", self.base);
                let result = fs::read_bytes(&path).and_then(|bytes| {
                    send_profile(&format!("app-{name}-{}", self.sequence), &bytes)
                });
                fs::write_bytes(&path, &[])?;
                if let Err(error) = result {
                    reply(json!({"error": error.to_string()}))?;
                }
            }
        }
        Ok(chunk.status.is_some())
    }

    pub fn stop(self) -> Result<(), Error> {
        self.child.kill()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = host::set_view_badge(super::VIEW, None);
        // The SDK exposes atomic replacement, but no file removal API.
        for ext in ["cpu", "snapshot", "state", "json", "cmd", "tmp"] {
            let path = format!("{}.{ext}", self.base);
            if fs::stat(&path).is_ok() {
                let _ = fs::write_bytes(&path, &[]);
            }
        }
    }
}
