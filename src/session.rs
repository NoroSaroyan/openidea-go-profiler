use super::{config::Launch, nonce, rates::Rates};
use openidea_plugin::host::{self, Child, Command, fs};
use openidea_plugin::{Error, Project};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant};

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
    pub output_position: u64,
    pub stats: Option<serde_json::Value>,
    pub stalled: bool,
    heartbeat: Instant,
    last_time: u64,
    variables: usize,
    files: SessionFiles,
    sequence: u32,
    pub waiting: Option<String>,
    pub capture_token: Option<(u64, Instant)>,
}

// Own the private files from the first write, including when launch fails
// before there is a running child to put in a Session.
struct SessionFiles {
    base: String,
}

impl SessionFiles {
    fn path(&self, extension: &str) -> String {
        format!("{}.{extension}", self.base)
    }
}

impl Drop for SessionFiles {
    fn drop(&mut self) {
        // The SDK exposes atomic replacement, but no file removal API.
        for ext in ["cpu", "snapshot", "state", "json", "cmd", "tmp", "rates"] {
            let path = self.path(ext);
            if fs::stat(&path).is_ok() {
                let _ = fs::write_bytes(&path, &[]);
            }
        }
    }
}

pub struct Update {
    pub live: serde_json::Value,
    pub ended: bool,
    pub profile: Option<(String, Vec<u8>)>,
    pub dump: Option<Vec<u8>>,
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
    let rates = Rates::read()?;
    let mut replacements = serde_json::Map::new();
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
        replacements.insert(overlay_path, json!(path));
    }
    let id = nonce().to_string();
    let files = SessionFiles {
        base: format!("{dir}/session-{id}"),
    };
    fs::write_bytes(&files.path("rates"), json!(rates).to_string().as_bytes())?;
    let overlay = files.path("json");
    fs::write_bytes(
        &overlay,
        json!({"Replace": replacements}).to_string().as_bytes(),
    )?;
    let mut command = Command::new("go");
    if launch.dir != "." {
        command = command.args(["-C", &launch.dir]);
    }
    command = command
        .args(["run", &format!("-overlay={overlay}")])
        .args(launch.flags)
        .arg(&launch.target)
        .args(launch.args)
        .env("OPENIDEA_GO_PROFILER_SESSION", &files.base);
    let variables = launch.env.len();
    command.env.extend(launch.env);
    let child = host::start(&command, Some(project)).map_err(|error| match error {
        Error::Invalid(message) if message.contains("only new variables") => Error::Failed(
            format!("{message}. Remove the duplicate from the configuration or environment file, or turn off automatic .env loading in Settings."),
        ),
        other => other,
    })?;
    child.close_stdin()?;
    Ok(Session {
        root,
        child,
        finished: false,
        target: launch.package,
        variables,
        files,
        sequence: 0,
        waiting: None,
        capture_token: None,
        id,
        key: launch.key,
        label: launch.label,
        agent: false,
        agent_capture: false,
        recording: false,
        output: String::new(),
        output_position: 0,
        stats: None,
        stalled: false,
        heartbeat: Instant::now(),
        last_time: 0,
    })
}

impl Session {
    pub fn capture(&mut self, kind: &str, token: Option<u64>) -> Result<(), Error> {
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
                | "goroutinedump"
                | "goroutineleak"
                | "mutex"
                | "block"
                | "threadcreate"
        ) {
            return Err("Unknown Go capture type.".into());
        }
        fs::write_bytes(&self.files.path("cmd"), kind.as_bytes())?;
        self.waiting = Some(kind.to_owned());
        // Match the webview's request timeout so a closed view can't block
        // future captures indefinitely.
        self.capture_token = token.map(|t| (t, Instant::now() + Duration::from_secs(50)));
        Ok(())
    }

    pub fn poll(&mut self, restore: bool, capture: Option<u64>) -> Result<Update, Error> {
        let other = self.capture_token.filter(|(t, _)| Some(*t) != capture);
        let defer_capture = other.is_some_and(|(_, deadline)| Instant::now() < deadline);
        // The last output chunk can contain the exit status for a completed
        // capture. Leave both for the requester while observers see metrics.
        let (output, exit) = if defer_capture {
            (String::new(), None)
        } else {
            let chunk = self.child.poll(128 << 10)?;
            (chunk.stdout + &chunk.stderr, chunk.status)
        };
        // JS string offsets count UTF-16 code units. The replay buffer itself
        // stays bounded in bytes and starts on a UTF-8 character boundary.
        self.output_position += output.encode_utf16().count() as u64;
        self.output.push_str(&output);
        if self.output.len() > 65536 {
            self.output
                .drain(..self.output.ceil_char_boundary(self.output.len() - 65536));
        }
        let path = self.files.path("state");
        let state: Option<State> = match fs::read_range(&path, 0, 8192) {
            Ok(data) => Some(
                serde_json::from_slice(&data.data).map_err(|_| "Invalid application metrics.")?,
            ),
            Err(Error::NotFound(_)) => None,
            Err(err) => return Err(err),
        };
        let mut result = None;
        let mut dump = None;
        let mut error = None;
        if let Some(s) = &state {
            if self.last_time != s.time {
                self.last_time = s.time;
                self.heartbeat = Instant::now();
            }
            if !defer_capture && s.sequence > self.sequence {
                self.sequence = s.sequence;
                self.capture_token = None;
                if let Some(kind) = self.waiting.take() {
                    if !s.error.is_empty() {
                        error = other.is_none().then(|| s.error.clone());
                    } else if kind != "record" {
                        let (name, suffix) = if kind == "finish" {
                            ("cpu", "cpu")
                        } else {
                            (kind.as_str(), "snapshot")
                        };
                        let path = self.files.path(suffix);
                        // An expired request can be cleared by another window
                        // or MCP, but neither may read or retain its payload.
                        let bytes = other.is_none().then(|| fs::read_bytes(&path));
                        fs::write_bytes(&path, &[])?;
                        match bytes {
                            None => {}
                            Some(Ok(data)) if kind == "goroutinedump" => dump = Some(data),
                            Some(Ok(data)) if !data.is_empty() => {
                                result = Some((format!("app-{name}-{}", self.sequence), data))
                            }
                            Some(Ok(_)) => {
                                error = Some("The runtime returned an empty profile.".into())
                            }
                            Some(Err(e)) => error = Some(e.to_string()),
                        }
                    }
                }
            }
        }
        self.stalled = self.heartbeat.elapsed().as_secs() > if state.is_some() { 15 } else { 90 };
        let ended = exit.is_some();
        // A failed heartbeat leaves the last state file in place, even after
        // the helper releases the CPU profiler. Keep the sample, stop the timer.
        self.recording = !ended && !self.stalled && state.as_ref().is_some_and(|s| s.recording);
        self.stats = state.as_ref().map(|s| {
            json!({
                "pid":s.pid,"cpu":s.cpu,"heap":s.heap,"goroutines":s.goroutines,
                "recording":self.recording,"recordingMs":if self.recording {s.recording_ms} else {0},
                "time":s.time,"rates":s.rates,"version":s.version,"leaks":s.leaks
            })
        });
        self.finished = ended;
        if ended && self.waiting.is_some() && other.is_none() {
            error = Some("The process exited before completing the capture.".into());
        }
        Ok(Update {
            live: json!({"id":self.id,"key":self.key,"label":self.label,"target":self.target,
            "variables":self.variables,"restored":restore,"position":self.output_position,
            "output":if restore { &self.output } else { &output },"exit":exit,"waiting":self.waiting.is_some(),
            "stalled":self.stalled,"stats":self.stats,"agent":self.agent}),
            ended,
            profile: result,
            dump,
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
    }
}

#[test]
fn recording_status_requires_a_fresh_heartbeat() {
    let mock = openidea_plugin::mock::MockHost::install()
        .with_capabilities(&["project.read", "process:go"]);
    mock.set_project_root(Some("/project"));
    let project = mock.invocation().project().unwrap();
    let config = crate::config::resolve(&project, ".", None, vec![], true).unwrap();
    let mut run = launch(&project, config).unwrap();
    let path = run.files.path("state");
    let publish = |time: u64| {
        let state = json!({"PID":42,"Time":time,"Leaks":false,"Version":"go1.26","Rates":{},
            "CPU":1,"Heap":10,"Goroutines":3,"Recording":true,"RecordingMs":1500,
            "Sequence":1,"Error":""});
        fs::write_bytes(&path, state.to_string().as_bytes()).unwrap();
    };
    publish(1);
    run.poll(false, None).unwrap();
    assert!(run.recording && !run.stalled);
    run.heartbeat -= std::time::Duration::from_secs(17);
    let update = run.poll(false, None).unwrap();
    assert!(run.stalled && !run.recording);
    assert_eq!(update.live["stats"]["recording"], false);
    assert_eq!(update.live["stats"]["recordingMs"], 0);
    assert!(run.capture("record", None).is_err());
    publish(2);
    let update = run.poll(false, None).unwrap();
    assert!(run.recording && !run.stalled);
    assert_eq!(update.live["stats"]["recordingMs"], 1500);
}
