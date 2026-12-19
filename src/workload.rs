use crate::{
    config, deliver, fs, nonce, rates::Rates, run_go, test_command, test_flag, verify_workload,
};
use openidea_plugin::{Error, Project};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workload {
    kind: String,
    #[serde(default)]
    also: Vec<String>,
    package: String,
    filter: String,
    benchmark: bool,
    config: Option<String>,
}

struct Outputs(Vec<(String, String)>);
impl Drop for Outputs {
    fn drop(&mut self) {
        for (_, path) in &self.0 {
            let _ = fs::write_bytes(path, &[]);
        }
    }
}

impl Workload {
    pub fn run(self, project: &Project, scratch: &mut Option<String>) -> Result<(), Error> {
        let launch = config::test(
            project,
            &self.package,
            self.config,
            &self.filter,
            self.benchmark,
        )?;
        if scratch.is_none() {
            *scratch = Some(format!("{}/capture-{}", fs::plugin_dir()?, nonce()));
        }
        let base = scratch.as_deref().unwrap();
        let mut files = Outputs(Vec::new());
        for kind in std::iter::once(self.kind).chain(self.also) {
            test_flag(&kind)?;
            if files.0.iter().any(|(k, _)| k == &kind) {
                continue;
            }
            let path = format!("{base}-{kind}.pprof");
            fs::write_bytes(&path, &[])?;
            files.0.push((kind, path));
        }
        let rates = Rates::read()?;
        let (first, path) = &files.0[0];
        let mut command = test_command(first, &launch.target, &self.filter, self.benchmark, path)?;
        command.args.splice(1..1, launch.flags);
        for (i, (kind, path)) in files.0.iter().enumerate() {
            if i > 0 {
                command.args.insert(
                    command.args.len() - 1,
                    format!("-{}={path}", test_flag(kind)?),
                );
            }
            if let Some(flag) = rates.flag(kind) {
                command.args.insert(command.args.len() - 1, flag);
            }
        }
        if launch.dir != "." {
            command.args.splice(..0, ["-C".into(), launch.dir]);
        }
        command.env.extend(launch.env);
        let (stdout, stderr) = run_go(project, &command, "Profiling Go tests")?;
        verify_workload(&stdout, self.benchmark, &self.filter)?;
        let mut log = String::new();
        for line in stdout.lines() {
            if let Ok(event) = serde_json::from_str::<serde_json::Value>(line)
                && let Some(s) = event["Output"].as_str()
            {
                log.push_str(s);
            }
        }
        log.push_str(&stderr);
        if log.len() > 65536 {
            log.drain(..log.ceil_char_boundary(log.len() - 65536));
            log.insert_str(0, "… earlier output omitted …\n");
        }
        let mode = if self.benchmark { "bench" } else { "test" };
        let root = project.root()?;
        let mut bytes = 0;
        let mut captures = Vec::new();
        for (kind, path) in &files.0 {
            let data = fs::read_bytes(path)?;
            bytes += data.len();
            if data.is_empty() || data.len() > 16 << 20 || bytes > 32 << 20 {
                return Err("Missing or oversized Go profile. Use fewer capture types or a shorter workload.".into());
            }
            captures.push((kind, data));
        }
        for (index, (kind, data)) in captures.iter().enumerate() {
            let info = json!({"index":index,"count":captures.len(),"package":launch.package,"filter":self.filter,
                "rates":rates,"output":if index==0 {log.as_str()}else{""}});
            deliver(&root, &format!("{mode}-{kind}"), data, None, Some(&info))?;
        }
        Ok(())
    }
}
