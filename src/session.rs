use super::{config::Launch, nonce, rates::Rates};
use openidea_plugin::host::{self, Child, Command, fs};
use openidea_plugin::{Error, Project};
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;

pub struct Session {
    pub root: String,
    child: Child,
    finished: bool,
    pub id: String,
    pub key: String,
    pub label: String,
    pub target: String,
    pub agent: bool,
    pub agent_capture: bool,
    pub recording: bool,
    pub output: String,
    pub stats: Option<serde_json::Value>,
    pub stalled: bool,
    heartbeat: Instant,
    last_time: u64,
    variables: usize,
    base: String,
    sequence: u32,
    pub waiting: Option<String>,
}

pub struct Update {
    pub live: serde_json::Value,
    pub ended: bool,
    pub profile: Option<(String, Vec<u8>)>,
    pub error: Option<String>,
}

// Only the IDE chooses file paths. The process can acknowledge a command, but
// cannot tell the plugin to open another file.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    #[serde(rename = "PID")]
    pid: u32,
    time: u64,
    leaks: bool,
    version: String,
    rates: serde_json::Value,
    #[serde(rename = "CPU")]
    cpu: f64,
    heap: u64,
    goroutines: u32,
    recording: bool,
    #[serde(default)]
    recording_ms: u64,
    sequence: u32,
    error: String,
}

pub fn launch(project: &Project, launch: Launch) -> Result<Session, Error> {
    let root = project.root()?;
    let dir = fs::plugin_dir()?;
    let id = nonce().to_string();
    let base = format!("{dir}/session-{id}");
    let rates = Rates::read()?;
    fs::write_bytes(
        &format!("{base}.rates"),
        json!(rates).to_string().as_bytes(),
    )?;
    let mut files = serde_json::Map::new();
    for (name, code) in [
        ("live.go", include_str!("../tools/live.go")),
        ("cpu_unix.go", include_str!("../tools/cpu_unix.go")),
        ("cpu_windows.go", include_str!("../tools/cpu_windows.go")),
    ] {
        let overlay_path = format!("{}/zz_openidea_profiler_{name}", launch.target);
        if project.exists(&format!("{}/zz_openidea_profiler_{name}", launch.package))? {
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
    let mut command = Command::new("go");
    if launch.dir != "." {
        command = command.args(["-C", &launch.dir]);
    }
    command = command
        .args(["run", &format!("-overlay={overlay}")])
        .args(launch.flags)
        .arg(&launch.target)
        .args(launch.args)
        .env("OPENIDEA_GO_PROFILER_SESSION", &base);
    let variables = launch.env.len();
    command.env.extend(launch.env);
    let child = host::start(&command, Some(project)).map_err(|error| {
        let _ = fs::write_bytes(&overlay, &[]);
        match error {
            Error::Invalid(message) if message.contains("only new variables") => Error::Failed(
                format!("{message}. Remove the duplicate from the configuration or environment file, or turn off automatic .env loading in Settings."),
            ),
            other => other,
        }
    })?;
    child.close_stdin()?;
    Ok(Session {
        root,
        child,
        finished: false,
        target: launch.package,
        variables,
        base,
        sequence: 0,
        waiting: None,
        id,
        key: launch.key,
        label: launch.label,
        agent: false,
        agent_capture: false,
        recording: false,
        output: String::new(),
        stats: None,
        stalled: false,
        heartbeat: Instant::now(),
        last_time: 0,
    })
}

impl Session {
    pub fn capture(&mut self, kind: &str) -> Result<(), Error> {
        if self.stalled {
            return Err("The runtime helper stopped responding. Stop and restart this run.".into());
        }
        if (kind == "record" && self.recording) || (kind == "finish" && !self.recording) {
            return Err("The CPU recording state changed. Refresh this run.".into());
        }
        if kind == "goroutineleak" && self.stats.as_ref().is_some_and(|s| s["leaks"] == false) {
            return Err("This runtime does not support goroutine leak profiles.".into());
        }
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

    pub fn poll(&mut self, restore: bool) -> Result<Update, Error> {
        let chunk = self.child.poll(128 << 10)?;
        let output = chunk.stdout + &chunk.stderr;
        self.output.push_str(&output);
        if self.output.len() > 65536 {
            self.output
                .drain(..self.output.ceil_char_boundary(self.output.len() - 65536));
        }
        let path = format!("{}.state", self.base);
        let state: Option<State> = match fs::read_range(&path, 0, 8192) {
            Ok(data) => Some(
                serde_json::from_slice(&data.data).map_err(|_| "Invalid application metrics.")?,
            ),
            Err(Error::NotFound(_)) => None,
            Err(err) => return Err(err),
        };
        let mut result = None;
        let mut error = None;
        if let Some(s) = &state {
            self.recording = s.recording;
            if self.last_time != s.time {
                self.last_time = s.time;
                self.heartbeat = Instant::now();
            }
            if s.sequence > self.sequence {
                self.sequence = s.sequence;
                if let Some(kind) = self.waiting.take() {
                    if !s.error.is_empty() {
                        error = Some(s.error.clone());
                    } else if kind != "record" {
                        let (name, suffix) = if kind == "finish" {
                            ("cpu", "cpu")
                        } else {
                            (kind.as_str(), "snapshot")
                        };
                        let path = format!("{}.{suffix}", self.base);
                        let bytes = fs::read_bytes(&path);
                        fs::write_bytes(&path, &[])?;
                        match bytes {
                            Ok(data) if !data.is_empty() => {
                                result = Some((format!("app-{name}-{}", self.sequence), data))
                            }
                            Ok(_) => error = Some("The runtime returned an empty profile.".into()),
                            Err(e) => error = Some(e.to_string()),
                        }
                    }
                }
            }
        }
        self.stats = state.as_ref().map(|s| json!({"pid":s.pid,"cpu":s.cpu,"heap":s.heap,"goroutines":s.goroutines,
            "recording":s.recording,"recordingMs":s.recording_ms,"time":s.time,"rates":s.rates,"version":s.version,"leaks":s.leaks}));
        self.stalled = self.heartbeat.elapsed().as_secs() > if state.is_some() { 15 } else { 90 };
        let ended = chunk.status.is_some();
        self.finished = ended;
        if ended && self.waiting.is_some() {
            error = Some("The process exited before completing the capture.".into());
        }
        Ok(Update {
            live: json!({"id":self.id,"key":self.key,"label":self.label,"target":self.target,
            "variables":self.variables,"restored":restore,"output":if restore { &self.output } else { &output },"exit":chunk.status,"waiting":self.waiting.is_some(),
            "stalled":self.stalled,"stats":self.stats,"agent":self.agent}),
            ended,
            profile: result,
            error,
        })
    }

    pub fn stop(mut self) -> Result<(), Error> {
        self.child.kill()?;
        self.finished = true;
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
        }
        // The SDK exposes atomic replacement, but no file removal API.
        for ext in ["cpu", "snapshot", "state", "json", "cmd", "tmp", "rates"] {
            let path = format!("{}.{ext}", self.base);
            if fs::stat(&path).is_ok() {
                let _ = fs::write_bytes(&path, &[]);
            }
        }
    }
}
