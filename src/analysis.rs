use crate::{
    config::{self, in_module, module_dir, parent, relative},
    null_device, package_path, reply, run_go,
};
use openidea_plugin::{
    Diagnostic, Error, Event, Position, Project, Range, Severity, SubscriptionOptions,
    host::{self, Command, fs, storage},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod fixes;

#[derive(Default)]
pub struct Analyzer {
    pub process_granted: bool,
    edits: fixes::Plan,
    inspections: VecDeque<fixes::Plan>,
    highlighted: BTreeMap<String, String>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Escape,
    Layout,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    #[default]
    Package,
    File,
    Project,
    Changed,
    Tree,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    kind: Kind,
    #[serde(default)]
    scope: Scope,
    #[serde(default)]
    package: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    injected: bool,
    #[serde(default)]
    arch: String,
    #[serde(default)]
    exclude: String,
    #[serde(default)]
    env: String,
    #[serde(default)]
    dotenv: bool,
    config: Option<String>,
}

#[derive(Default, Deserialize, Serialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    enabled: bool,
    threshold: u32,
}

pub fn settings(root: &str) -> Settings {
    storage::get(&format!("inspection:{root}"))
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn subscribe() -> Result<(), Error> {
    host::subscribe_paths_with_options(
        "file-saved",
        &SubscriptionOptions::new(["**/*.go"]).with_debounce_ms(500),
    )
}

fn project_file(path: &str) -> bool {
    path.ends_with(".go") && !path.ends_with("_test.go") && included_path(path)
}

fn included_path(path: &str) -> bool {
    path.len() <= 1024
        && !path.contains([':', '\\'])
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|p| {
            p.is_empty()
                || p.starts_with(['.', '_'])
                || matches!(p, "vendor" | "testdata" | "node_modules")
        })
}

pub fn suggestions(project: &Project, root: &str) -> Vec<String> {
    project
        .find_files("**/*.go", 1200)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| relative(root, &path))
        .filter(|path| project_file(path))
        .collect()
}

fn go_in(dir: &str) -> Command {
    if dir == "." {
        Command::new("go")
    } else {
        Command::new("go").args(["-C", dir])
    }
}

fn file_target(project: &Project, path: &str) -> Result<String, Error> {
    let path = path.trim_start_matches("./");
    if !project_file(path) || !project.exists(path)? {
        return Err("Choose a saved, non-test Go file inside this project.".into());
    }
    Ok(path.to_owned())
}

fn escape_command(
    project: &Project,
    options: &Options,
) -> Result<(Command, String, String), Error> {
    let (package, label) = match options.scope {
        Scope::File => {
            let path = file_target(project, &options.file)?;
            (package_path(parent(&path))?, path)
        }
        Scope::Package => {
            let package = package_path(&options.package)?;
            (package.clone(), package)
        }
        _ => return Err("Select a file or one package for escape analysis.".into()),
    };
    let launch = config::resolve(
        project,
        &package,
        options.config.clone(),
        vec![],
        !options.dotenv,
    )?;
    let mut vars = launch.env;
    for line in options
        .env
        .split(['\n', ';'])
        .map(|s| s.trim_end_matches('\r'))
        .filter(|s| !s.trim().is_empty())
    {
        let (key, value) = line
            .split_once('=')
            .ok_or("Enter one NAME=value per line.")?;
        let key = key.trim();
        if key.is_empty()
            || key.len() > 256
            || key.starts_with(|c: char| c.is_ascii_digit())
            || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || value.contains('\0')
            || value.len() > 4096
        {
            return Err(
                "Check variable names and values. Use NAME=value, up to 4 KiB per value.".into(),
            );
        }
        vars.insert(key.to_owned(), value.to_owned());
    }
    if vars.len() > 64 {
        return Err("OpenIDEA allows up to 64 additional environment variables.".into());
    }
    let mut cmd = go_in(&launch.dir).arg("build").args(launch.flags).args([
        "-o",
        null_device(&project.root()?),
        "-gcflags=-m=2",
        &launch.target,
    ]);
    cmd.env.extend(vars);
    Ok((cmd, launch.dir, label))
}

// go build emits paths relative to -C. Keep the entire package in the build
// (including sibling declarations), then narrow its diagnostics to the file.
fn compiler_output(log: &str, root: &str, dir: &str, file: Option<&str>) -> String {
    let mut output = String::new();
    for line in log.lines() {
        if let Some((path, message)) = line.split_once(".go:") {
            let raw = format!("{path}.go").replace('\\', "/");
            let path = relative(root, &raw).unwrap_or_else(|| {
                let name = raw.strip_prefix("./").unwrap_or(&raw);
                if dir == "." || raw.starts_with('/') || raw.contains(':') {
                    name.to_string()
                } else {
                    format!("{dir}/{name}")
                }
            });
            if file.is_none_or(|f| f == path) {
                output.push_str(&format!("{path}:{message}\n"));
            }
        } else if file.is_none() || line.starts_with("# ") {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

type Targets = BTreeMap<String, BTreeSet<String>>;

#[derive(Default)]
struct Selection {
    targets: Targets,
    files: BTreeSet<String>,
    label: String,
}

impl Selection {
    fn add_file(&mut self, project: &Project, file: String) -> Result<(), Error> {
        let package = package_path(parent(&file))?;
        let dir = module_dir(project, &package)?;
        self.targets
            .entry(dir.clone())
            .or_default()
            .insert(in_module(&package, &dir));
        self.files.insert(file);
        Ok(())
    }

    fn from_options(project: &Project, root: &str, options: &Options) -> Result<Self, Error> {
        let mut selection = Self::default();
        match options.scope {
            Scope::File => {
                let file = file_target(project, &options.file)?;
                selection.label = file.clone();
                selection.add_file(project, file)?;
            }
            Scope::Changed => {
                let repo = project
                    .vcs_status()?
                    .ok_or("Open a Git project to analyze uncommitted files.")?;
                let patch = project
                    .vcs_diff(None, Some("HEAD"))?
                    .ok_or("No Git working tree found.")?;
                for file in changed_files(&patch, &repo.root, root) {
                    if project.exists(&file)? {
                        selection.add_file(project, file)?;
                    }
                }
                if selection.files.is_empty() {
                    return Err("No changed, tracked Go files against HEAD. New files must be staged first.".into());
                }
                selection.label = "Uncommitted files".into();
            }
            Scope::Project => {
                selection.label = "Whole project".into();
                let modules = project.find_files("**/go.mod", 129)?;
                if modules.len() > 128 {
                    return Err("More than 128 Go modules found. Choose a narrower scope.".into());
                }
                for path in modules {
                    if let Some(file) = relative(root, &path)
                        && included_path(&file)
                        && let Ok(dir) = package_path(parent(&file))
                    {
                        selection
                            .targets
                            .entry(dir.trim_start_matches("./").to_owned())
                            .or_default()
                            .insert("./...".into());
                    }
                }
                if project.exists("go.mod")? || selection.targets.is_empty() {
                    selection
                        .targets
                        .entry(".".into())
                        .or_default()
                        .insert("./...".into());
                }
            }
            Scope::Package | Scope::Tree => {
                let package = package_path(&options.package)?;
                let dir = module_dir(project, &package)?;
                let suffix = if options.scope == Scope::Tree {
                    "/..."
                } else {
                    ""
                };
                selection.label = format!("{package}{suffix}");
                let target = format!("{}{suffix}", in_module(&package, &dir));
                selection.targets.entry(dir).or_default().insert(target);
            }
        }
        Ok(selection)
    }
}

// Read only file headers, never lines from a hunk that happen to start "+++".
fn changed_files(patch: &str, repo: &str, root: &str) -> BTreeSet<String> {
    patch
        .split("\ndiff --git ")
        .filter_map(|section| {
            let path = section
                .lines()
                .take_while(|line| !line.starts_with("@@"))
                .find_map(|line| {
                    line.strip_prefix("+++ b/")
                        .or_else(|| line.strip_prefix("rename to "))
                })?;
            relative(root, &format!("{repo}/{}", path.trim_end_matches('\t')))
        })
        .filter(|path| project_file(path))
        .collect()
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Row {
    name: String,
    file: String,
    line: u32,
    column: u32,
    size: u64,
    proposed: u64,
    padding: u64,
    #[serde(default)]
    injected: bool,
    #[serde(skip_serializing)]
    edit: Option<fixes::Edit>,
    #[serde(default)]
    editable: bool,
    #[serde(flatten)]
    details: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize, Serialize, Default)]
struct Report {
    arch: String,
    rows: Vec<Row>,
    skipped: Option<Vec<String>>,
}

fn layouts(
    project: &Project,
    root: &str,
    selection: &Selection,
    injected: bool,
    arch: &str,
) -> Result<Report, Error> {
    let path = format!("{}/layout.go", fs::plugin_dir()?);
    fs::write_bytes(&path, include_bytes!("../tools/layout.go"))?;
    let mut report = Report::default();
    let mut bytes = 0;
    for (dir, packages) in &selection.targets {
        let mut cmd = go_in(dir).args(["run", &path]);
        if !arch.is_empty() {
            if !matches!(arch, "386" | "amd64" | "arm64" | "arm" | "wasm") {
                return Err("Unsupported target architecture.".into());
            }
            cmd = cmd.arg(&format!("-arch={arch}"));
        }
        if injected {
            cmd = cmd.arg("-injected");
        }
        let result = run_go(project, &cmd.args(packages), "Inspecting Go struct layouts");
        let (stdout, _) = match result {
            // One module with a broken Go configuration must not discard
            // usable results from its neighbors. Never swallow cancellation.
            Err(Error::Failed(message))
                if selection.targets.len() > 1 && message.starts_with("go failed (") =>
            {
                report
                    .skipped
                    .get_or_insert_default()
                    .push(format!("{dir}: {message}"));
                continue;
            }
            result => result?,
        };
        bytes += stdout.len();
        if bytes > 5 << 20 {
            return Err("Layout report is over 5 MiB. Choose a smaller scope.".into());
        }
        let part: Report =
            serde_json::from_str(&stdout).map_err(|_| "Couldn't read the struct layout report.")?;
        report.arch = part.arch;
        report
            .skipped
            .get_or_insert_default()
            .extend(part.skipped.unwrap_or_default());
        for mut row in part.rows {
            let Some(file) = relative(root, &row.file) else {
                continue;
            };
            if project_file(&file)
                && (selection.files.is_empty() || selection.files.contains(&file))
            {
                row.file = file;
                report.rows.push(row);
            }
        }
    }
    Ok(report)
}

impl Analyzer {
    pub fn project_closed(&mut self, root: &str) {
        if self.edits.root == root {
            self.edits = fixes::Plan::default();
        }
        self.inspections.retain(|plan| plan.root != root);
        self.highlighted.retain(|_, owner| owner != root);
    }

    pub fn run(&mut self, project: &Project, options: Options) -> Result<(), Error> {
        let root = project.root()?;
        if options.kind == Kind::Escape {
            let (mut command, dir, target) = escape_command(project, &options)?;
            let logs = format!("{}/go-events-{}", fs::plugin_dir()?, crate::nonce());
            let mut uri = String::from("file://");
            let path = logs.replace('\\', "/");
            if !path.starts_with('/') {
                uri.push('/');
            }
            for byte in path.bytes() {
                if byte.is_ascii_alphanumeric() || b"/:._-".contains(&byte) {
                    uri.push(byte as char);
                } else {
                    uri.push_str(&format!("%{byte:02X}"));
                }
            }
            if let Some(flag) = command.args.iter_mut().find(|f| *f == "-gcflags=-m=2") {
                flag.push_str(&format!(" -json=0,{uri}"));
            }
            let (_, stderr) = run_go(project, &command, "Analyzing Go escape decisions")?;
            let result = compiler_output(
                &stderr,
                &root,
                &dir,
                (options.scope == Scope::File).then_some(&target),
            );
            let package = if options.scope == Scope::File {
                parent(&target)
            } else {
                &target
            };
            let path = format!("{}/functions.go", fs::plugin_dir()?);
            fs::write_bytes(&path, include_bytes!("../tools/functions.go"))?;
            let only = if options.scope == Scope::File {
                target.as_str()
            } else {
                ""
            };
            let symbols = Command::new("go").args(["run", &path, package, &logs, only]);
            let (stdout, _) = run_go(project, &symbols, "Mapping Go functions")?;
            let mapped: serde_json::Value =
                serde_json::from_str(&stdout).map_err(|_| "Couldn't read the Go function map.")?;
            let mut response = json!({"analysis":"escape", "target":target, "result":result, "dir":dir, "functions":mapped["functions"],"events":mapped["events"],"revisions":mapped["revisions"]});
            if response.to_string().len() > 7 << 20 {
                response["events"] = serde_json::Value::Null;
            }
            return reply(response);
        }
        let selection = Selection::from_options(project, &root, &options)?;
        let mut report = layouts(project, &root, &selection, options.injected, &options.arch)?;
        let excludes: Vec<_> = options
            .exclude
            .split(',')
            .map(str::trim)
            .map(|p| p.trim_end_matches('/'))
            .filter(|p| !p.is_empty())
            .collect();
        report.rows.retain(|r| {
            !excludes
                .iter()
                .any(|p| r.file == *p || r.file.starts_with(&format!("{p}/")))
        });
        if !options.arch.is_empty() {
            for row in &mut report.rows {
                row.edit = None;
            }
        }
        self.edits = fixes::Plan::prepare(project, &root, &mut report.rows);
        let files = report
            .rows
            .iter()
            .filter(|r| !r.injected)
            .map(|r| r.file.clone())
            .collect();
        if options.arch.is_empty() {
            self.publish(project, &root, &files, &report.rows);
        }
        reply(
            json!({"analysis":"layout", "target":selection.label,"result":report, "report":self.edits.id}),
        )
    }

    pub fn configure(&mut self, project: &Project, value: Settings) -> Result<(), Error> {
        let root = project.root()?;
        if value.enabled {
            if !self.process_granted {
                return Err(Error::Denied("process:go".into()));
            }
            subscribe()?;
            if !settings(&root).enabled
                && !host::confirm(
                    "Enable Go struct inspections?",
                    &format!(
                        "Run Go tooling when you save Go files in {root}? Only enable this for trusted projects. Inspections never edit files."
                    ),
                )?
            {
                return reply(json!({"inspection":settings(&root)}));
            }
        }
        storage::set(&format!("inspection:{root}"), &json!(value).to_string())?;
        self.inspections.retain(|plan| plan.root != root);
        self.highlighted.retain(|path, owner| {
            if *owner != root {
                return true;
            }
            let _ = host::publish_diagnostics(path, &[]);
            false
        });
        reply(json!({"inspection":value}))
    }

    fn clear_highlight(&mut self, path: &str) {
        if self.highlighted.remove(path).is_some() {
            let _ = host::publish_diagnostics(path, &[]);
        }
    }

    pub fn handle_events(&mut self, events: &[Event]) {
        let paths: BTreeSet<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::FileSaved(path) => Some(path),
                Event::DocumentChanged(change) => {
                    if let Some(root) = &change.project {
                        self.clear_highlight(&format!("{root}/{}", change.path));
                    }
                    None
                }
                _ => None,
            })
            .collect();
        let mut projects: BTreeMap<String, Selection> = BTreeMap::new();
        for path in paths {
            let Some(project) = host::project_of(path) else {
                continue;
            };
            let Ok(root) = project.root() else { continue };
            let Some(file) = relative(&root, path).filter(|f| project_file(f)) else {
                continue;
            };
            self.edits.forget(&root, &file);
            for plan in &mut self.inspections {
                plan.forget(&root, &file);
            }
            self.clear_highlight(path);
            if self.process_granted && settings(&root).enabled {
                let _ = projects.entry(root).or_default().add_file(&project, file);
            }
        }
        for (root, selection) in projects {
            let Some(project) = host::project_of(&root) else {
                continue;
            };
            if let Ok(mut report) = layouts(&project, &root, &selection, false, "") {
                let threshold = u64::from(settings(&root).threshold);
                report.rows.retain(|row| {
                    !row.injected && row.size > row.proposed && row.padding > threshold
                });
                self.publish(&project, &root, &selection.files, &report.rows);
                let plan = fixes::Plan::prepare(&project, &root, &mut report.rows);
                if plan.bytes() > 0 {
                    self.inspections.push_front(plan);
                    while self.inspections.len() > 32
                        || self
                            .inspections
                            .iter()
                            .map(fixes::Plan::bytes)
                            .sum::<usize>()
                            > 8 << 20
                    {
                        self.inspections.pop_back();
                    }
                }
            }
        }
    }

    fn publish(&mut self, project: &Project, root: &str, files: &BTreeSet<String>, rows: &[Row]) {
        for file in files {
            let path = format!("{root}/{file}");
            let Ok(source) = project.read_file(file) else {
                continue;
            };
            let lines: Vec<_> = source.lines().collect();
            let mut items = Vec::new();
            for row in rows
                .iter()
                .filter(|row| row.file == *file && !row.injected && row.proposed < row.size)
            {
                let line = row.line.saturating_sub(1);
                let Some(content) = lines.get(line as usize) else {
                    continue;
                };
                let byte = row.column.saturating_sub(1) as usize;
                if !content
                    .get(byte..)
                    .is_some_and(|s| s.starts_with(&row.name))
                {
                    continue;
                }
                let start = Position::new(line, content[..byte].encode_utf16().count() as u32);
                let end = Position::new(
                    line,
                    start.character + row.name.encode_utf16().count() as u32,
                );
                let message = format!(
                    "{} has {} bytes of padding. Reordering can reduce its size from {} to {} bytes. Review in Go Optimization.",
                    row.name, row.padding, row.size, row.proposed
                );
                items.push(
                    Diagnostic::new(Range::new(start, end), Severity::Warning, message)
                        .code("GoStructLayout"),
                );
            }
            if host::publish_diagnostics(&path, &items).is_ok() && !items.is_empty() {
                self.highlighted.insert(path, root.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests;
