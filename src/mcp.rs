use crate::{Profiler, config, history, profile, reply};
use openidea_plugin::{Error, Invocation, McpProvider, host};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Args {
    session: Option<String>,
    package: Option<String>,
    config: Option<String>,
    args: Vec<String>,
    kind: Option<String>,
    profile: Option<String>,
    metric: Option<String>,
    limit: Option<usize>,
}

impl McpProvider for Profiler {
    fn call(&mut self, tool: &str, arguments: &str, ctx: &Invocation) -> Result<String, Error> {
        if host::setting_bool("agentAccess") != Some(true) {
            return Err(
                "Profiler agent access is off. Enable it in Go Profiler settings for this project."
                    .into(),
            );
        }
        let project = ctx.project().ok_or("Open a Go project first.")?;
        let root = project.root()?;
        let args: Args =
            serde_json::from_str(arguments).map_err(|_| "Invalid profiler arguments.")?;
        let session = || args.session.as_deref().ok_or("Specify a session ID.");
        let result = match tool {
            "run_with_profiler" => {
                let launch = config::resolve(
                    &project,
                    args.package.as_deref().ok_or("Specify the main package.")?,
                    args.config,
                    args.args,
                    true,
                )?;
                let id = self.start(&project, launch, true)?;
                let _ = reply(json!({"refreshRuns":true}));
                json!({"session":id,"status":"starting"})
            }
            "stop_profiled_run" => {
                let id = self.run_id(&root, Some(session()?))?;
                if !self.sessions[&id].agent {
                    return Err("Only agent-launched runs can be stopped through MCP.".into());
                }
                let result = self.sessions.remove(&id).unwrap().stop();
                self.badge(&root);
                let _ = reply(json!({"ended":true,"session":id}));
                result?;
                json!({"session":id,"status":"stopped"})
            }
            "list_profiled_runs" | "get_profiled_run_output" | "list_profiles" => {
                // Session::poll protects tagged webview requests. Also leave
                // untagged manual captures alone: MCP has no token of its own.
                let ids: Vec<_> = self
                    .sessions
                    .values()
                    .filter(|s| {
                        s.root == root
                            && (s.agent_capture || s.waiting.is_none() || s.capture_token.is_some())
                    })
                    .map(|s| s.id.clone())
                    .collect();
                for id in ids {
                    if let Some(error) = self.advance_agent(&root, &id, false)? {
                        return Err(error.into());
                    }
                }
                match tool {
                    "list_profiles" => {
                        if !history::enabled() {
                            return Err("Turn on profile retention to list stored captures.".into());
                        }
                        json!({"profiles":history::list(&root)?.into_iter().filter(|p|!p.hidden).collect::<Vec<_>>()})
                    }
                    "get_profiled_run_output" => {
                        let id = self.run_id(&root, Some(session()?))?;
                        json!({"session":id,"output":self.sessions[&id].output})
                    }
                    _ => {
                        let runs:Vec<_>=self.sessions.values().filter(|s|s.root==root).map(|s|
                            json!({"session":s.id,"package":s.target,"configuration":s.key,"agent":s.agent,"recording":s.recording,
                            "pending":s.waiting,"stats":s.stats,"stalled":s.stalled})).collect();
                        json!({"runs":runs})
                    }
                }
            }
            "take_profile" | "start_cpu_recording" | "stop_cpu_recording" => {
                if !history::enabled() {
                    return Err("Enable profile retention before capturing through MCP.".into());
                }
                // Verify the storage grant before requesting a capture.
                history::list(&root)?;
                let id = self.run_id(&root, Some(session()?))?;
                let run = self.sessions.get_mut(&id).unwrap();
                if run.stats.is_none() {
                    return Err(
                        "Wait for a live sample from list_profiled_runs before capturing.".into(),
                    );
                }
                let kind = match tool {
                    "start_cpu_recording" => "record",
                    "stop_cpu_recording" => "finish",
                    _ => args
                        .kind
                        .as_deref()
                        .filter(|k| !matches!(*k, "record" | "finish" | "goroutinedump"))
                        .ok_or("Choose a snapshot type.")?,
                };
                run.capture(kind, None)?;
                run.agent_capture = true;
                json!({"session":id,"queued":kind,"next":"Use list_profiled_runs for status and list_profiles for completed captures."})
            }
            "profile_summary"
            | "profile_top_frames"
            | "profile_call_paths"
            | "profile_source_lines" => {
                if !history::enabled() {
                    return Err("Profile retention is off.".into());
                }
                let (entry, data) = history::get(
                    &root,
                    args.profile
                        .as_deref()
                        .ok_or("Specify the stored profile ID.")?,
                )?;
                if entry.hidden {
                    return Err("That profile is hidden.".into());
                }
                profile::query(
                    &data,
                    tool,
                    args.metric.as_deref(),
                    args.limit.unwrap_or(20).clamp(1, 100),
                )?
            }
            _ => return Err(Error::NotFound(tool.into())),
        };
        Ok(result.to_string())
    }
}

impl Profiler {
    pub(super) fn advance_agent(
        &mut self,
        root: &str,
        id: &str,
        restore: bool,
    ) -> Result<Option<String>, Error> {
        let run = self.sessions.get_mut(id).ok_or("Run has ended.")?;
        let update = match run.poll(restore, None) {
            Ok(update) => update,
            Err(error) => {
                self.sessions.remove(id);
                self.badge(root);
                let _ = reply(json!({"ended":true,"session":id}));
                return Err(error);
            }
        };
        if run.waiting.is_none() {
            run.agent_capture = false;
        }
        if update.ended {
            self.sessions.remove(id);
        }
        self.badge(root);
        let _ = reply(json!({"live":update.live}));
        if let Some((name, data)) = update.profile {
            history::save(root, &format!("{name}.pprof"), Some(id), &data)?;
            let _ = crate::history_reply(root);
        }
        Ok(update.error)
    }
}
