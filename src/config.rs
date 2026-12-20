use super::{package_path, reply};
use openidea_plugin::{Error, Invocation, Project};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn relative(root: &str, path: &str) -> Option<String> {
    let prefix = format!("{}/", root.replace('\\', "/").trim_end_matches('/'));
    path.replace('\\', "/")
        .strip_prefix(&prefix)
        .map(str::to_owned)
}

pub(super) fn parent(file: &str) -> &str {
    file.rsplit_once('/').map_or(".", |(dir, _)| dir)
}

pub fn selected_file(ctx: &Invocation, root: &str) -> Option<String> {
    let path = ctx
        .selected_paths()
        .into_iter()
        .next()
        .or_else(|| ctx.editor().map(|e| e.path()))?;
    let file = relative(root, &path)?;
    if !file.ends_with(".go") {
        return None;
    }
    Some(file)
}

pub fn selected(ctx: &Invocation, root: &str) -> Option<String> {
    package_path(parent(&selected_file(ctx, root)?)).ok()
}

// Keep discovery read-only. Check the package clause after comments and build
// constraints; Go itself decides which files participate when the user runs it.
fn is_main(mut source: &str) -> bool {
    source = source.trim_start_matches('\u{feff}');
    loop {
        source = source.trim_start();
        if source.starts_with("//") {
            let Some((comment, rest)) = source.split_once('\n') else {
                return false;
            };
            if comment.trim_end() == "//go:build ignore" {
                return false;
            }
            source = rest;
        } else if source.starts_with("/*") {
            source = source.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            let mut words = source
                .split([' ', '\t', '\r', '\n', ';', '/'])
                .filter(|s| !s.is_empty());
            return words.next() == Some("package") && words.next() == Some("main");
        }
    }
}

pub(super) fn module_dir(project: &Project, package: &str) -> Result<String, Error> {
    let mut dir = package.trim_start_matches("./");
    while dir != "." && !project.exists(&format!("{dir}/go.mod"))? {
        dir = parent(dir);
    }
    Ok(dir.to_owned())
}

pub(super) fn module_name(project: &Project, dir: &str) -> Option<String> {
    let path = if dir == "." {
        "go.mod".into()
    } else {
        format!("{dir}/go.mod")
    };
    if project.stat(&path).is_ok_and(|s| s.size > 512 * 1024) {
        return None;
    }
    project.read_file(&path).ok()?.lines().find_map(|line| {
        let mut words = line.trim_start_matches('\u{feff}').split_whitespace();
        if words.next()? != "module" {
            return None;
        }
        let module = words.next()?.trim_matches(['"', '`']);
        (!module.is_empty() && module.len() <= 1024).then(|| module.to_owned())
    })
}

pub(super) fn in_module(package: &str, dir: &str) -> String {
    if dir == "." {
        return package.to_owned();
    }
    let suffix = &package[2 + dir.len()..];
    format!(".{suffix}")
}

// Read the subset of OpenIDEA's run.toml used by Go Build and plain go run
// configurations. Reconstruct the run with a small set of validated build flags.
#[derive(Default, Deserialize)]
#[serde(default)]
struct RunFile {
    configurations: Vec<RunConfig>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct RunConfig {
    id: String,
    name: String,
    kind: String,
    command: String,
    cwd: String,
    args: Vec<String>,
    params: BTreeMap<String, String>,
    env: BTreeMap<String, String>,
    #[serde(alias = "envFiles")]
    env_files: Vec<String>,
    #[serde(alias = "includeSystemEnv")]
    include_system_env: Option<bool>,
    #[serde(alias = "beforeLaunch")]
    before_launch: Vec<toml::Value>,
    #[serde(alias = "stdinFile")]
    stdin_file: Option<String>,
    #[serde(alias = "outputFile")]
    output_file: Option<String>,
    #[serde(alias = "allowParallel")]
    allow_parallel: bool,
}

impl RunConfig {
    fn package(&self, project: &Project) -> Option<String> {
        let param = |name| self.params.get(name).map(String::as_str);
        if self.kind != "go"
            || param("goKind").is_some_and(|kind| !matches!(kind, "build" | "test"))
            || param("runAfterBuild") == Some("false")
        {
            return None;
        }
        let (dir, target) = if let Some(target) = param("target") {
            (param("module").unwrap_or(""), target.trim())
        } else {
            if self.command != "go" || !matches!(self.args.first()?.as_str(), "run" | "build") {
                return None;
            }
            (self.cwd.as_str(), self.args.get(1)?.as_str())
        };
        if target.is_empty() || target.starts_with(['-', '/']) || target.contains('|') {
            return None;
        }
        let dir = if dir.is_empty() {
            ".".into()
        } else {
            package_path(dir).ok()?
        };
        let target = if target.ends_with(".go") {
            parent(target)
        } else {
            target
        };
        // The native JetBrains importer can save a full Go import path.
        let name = module_name(project, dir.trim_start_matches("./")).unwrap_or_default();
        if target == "." || target == name {
            return Some(dir);
        }
        let target = target.strip_prefix(&format!("{name}/")).unwrap_or(target);
        package_path(&format!("{dir}/{}", target.trim_start_matches("./"))).ok()
    }

    fn flags(&self, root: &str, dir: &str) -> Result<Vec<String>, Error> {
        let cwd = self.cwd.replace('\\', "/");
        let cwd = cwd.trim_end_matches('/');
        let relative = relative(root, cwd);
        let cwd = if cwd == root.replace('\\', "/").trim_end_matches('/') {
            "."
        } else {
            relative.as_deref().unwrap_or(cwd)
        };
        if !cwd.is_empty() && cwd.trim_start_matches("./") != dir.trim_start_matches("./") {
            return Err("The configuration working directory differs from the module root. Choose a matching working directory.".into());
        }
        if !self.before_launch.is_empty() || self.stdin_file.is_some() || self.output_file.is_some()
        {
            return Err(
                "Before-launch tasks and file redirection cannot be reproduced by the profiler."
                    .into(),
            );
        }
        if !self.command.is_empty() && self.command != "go" {
            return Err("Choose a configuration using the Go toolchain.".into());
        }
        if self
            .params
            .get("target")
            .is_some_and(|s| s.trim().ends_with(".go"))
            || self
                .args
                .get(1)
                .is_some_and(|s| s.ends_with(".go") && !s.starts_with('-'))
        {
            return Err("File-only configurations cannot use the profiling overlay. Choose a main package explicitly.".into());
        }
        if self
            .params
            .get("programArgs")
            .is_some_and(|s| !s.is_empty())
            && !self.params.contains_key("programArgv")
        {
            return Err("Save the program arguments in the Go configuration again to resolve their quoting.".into());
        }
        let raw = self
            .params
            .get("toolArgs")
            .map(String::as_str)
            .unwrap_or("");
        let mut flags = Vec::new();
        let mut words = raw.split_whitespace();
        while let Some(word) = words.next() {
            let flag = if word == "-tags" {
                format!("-tags={}", words.next().ok_or("Missing Go build tags.")?)
            } else {
                word.to_owned()
            };
            let tags = flag.strip_prefix("-tags=").is_some_and(|tags| {
                !tags.is_empty()
                    && tags.split(',').all(|tag| {
                        !tag.is_empty()
                            && tag
                                .chars()
                                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
                    })
            });
            if !tags
                && !matches!(
                    flag.as_str(),
                    "-race"
                        | "-trimpath"
                        | "-mod=readonly"
                        | "-mod=vendor"
                        | "-mod=mod"
                        | "-buildvcs=false"
                )
            {
                return Err("Unsupported Go build arguments. Supported flags are -tags, -race, -trimpath, -mod and -buildvcs=false.".into());
            }
            flags.push(flag);
        }
        if self.args.first().is_some_and(|s| s == "build") && self.args.len() > 2 {
            let actual = &self.args[1..self.args.len() - 1];
            if !actual.iter().map(String::as_str).eq(raw.split_whitespace()) {
                return Err("The saved build arguments differ from the configuration. Refresh it before profiling.".into());
            }
        }
        Ok(flags)
    }

    fn program_args(&self) -> Result<Vec<String>, Error> {
        if let Some(argv) = self.params.get("programArgv") {
            serde_json::from_str(argv)
                .map_err(|_| "Check program arguments in the Go run configuration.".into())
        } else if self.args.first().is_some_and(|op| op == "run") {
            Ok(self.args.get(2..).unwrap_or_default().to_vec())
        } else {
            Ok(Vec::new())
        }
    }
}

const RUN_FILES: [&str; 2] = [".openidea/run.local.toml", ".openidea/run.toml"];

fn saved(project: &Project, file: &str) -> Result<Vec<(String, String, RunConfig)>, Error> {
    if !project.exists(file)? {
        return Ok(Vec::new());
    }
    let doc: RunFile = toml::from_slice(&project.read_bytes(file)?)
        .map_err(|_| format!("Check the run configurations in {file}."))?;
    Ok(doc
        .configurations
        .into_iter()
        .filter_map(|config| {
            let package = config.package(project)?;
            let key = if config.id.is_empty() {
                &config.name
            } else {
                &config.id
            };
            Some((format!("{file}:{key}"), package, config))
        })
        .collect())
}

pub fn discover(ctx: &Invocation) -> Result<(), Error> {
    let project = ctx
        .project()
        .ok_or("Open a Go project to find main packages.")?;
    let root = project.root()?;
    let mut configurations = Vec::new();
    let mut tests = Vec::new();
    let mut warning = None;
    for file in RUN_FILES {
        match saved(&project, file) {
            Ok(entries) => {
                for (id, package, config) in entries {
                    if config.params.get("goKind").is_some_and(|k| k == "test") {
                        if !config.name.is_empty() {
                            tests.push(json!({"config":id,"runId":config.id,"package":package,"label":config.name,"filter":config.params.get("pattern")}));
                        }
                        continue;
                    }
                    // Values and saved program arguments stay on the project machine.
                    configurations.push(json!({
                        "config": id, "runId":config.id, "package": package, "label": config.name, "parallel":config.allow_parallel,
                        "variables": config.env.len(), "files": config.env_files.len()
                    }));
                }
            }
            Err(error) => warning = Some(error.to_string()),
        }
    }
    let mut files = project.find_files("**/main.go", 512)?;
    // The index also knows about entry points in files with other names.
    if let Ok(symbols) = project.symbols("main", 256) {
        files.extend(
            symbols
                .into_iter()
                .filter(|s| s.name == "main")
                .map(|s| s.location.path),
        );
    }
    let mut packages = BTreeSet::new();
    for path in files {
        let Some(file) = relative(&root, &path) else {
            continue;
        };
        if !file.ends_with(".go")
            || file.ends_with("_test.go")
            || file.split('/').any(|p| {
                p.starts_with(['.', '_']) || matches!(p, "vendor" | "testdata" | "node_modules")
            })
        {
            continue;
        }
        if let Ok(package) = package_path(parent(&file))
            && !packages.contains(&package)
            && project.read_file(&file).is_ok_and(|text| is_main(&text))
        {
            packages.insert(package);
        }
    }
    for package in packages {
        let dir = module_dir(&project, &package)?;
        let name = module_name(&project, &dir).map_or_else(
            || package.clone(),
            |name| format!("{name}{}", &in_module(&package, &dir)[1..]),
        );
        configurations.push(json!({"package":package, "label":format!("go build {name}")}));
    }
    let sources = super::editor::Sources::new(&project)?;
    reply(
        json!({"configurations": configurations,"tests":tests, "selected": selected(ctx, &root), "file": selected_file(ctx, &root),
            "root":root, "modules":sources.module_names(), "files": super::analysis::suggestions(&project, &root),
            "inspection": super::analysis::settings(&root), "warning":warning}),
    )
}

pub struct Launch {
    pub package: String,
    pub dir: String,
    pub target: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub key: String,
    pub label: String,
    pub flags: Vec<String>,
    pub parallel: bool,
}

pub fn resolve(
    project: &Project,
    package: &str,
    config: Option<String>,
    args: Vec<String>,
    skip_dotenv: bool,
) -> Result<Launch, Error> {
    resolve_target(project, package, config, args, skip_dotenv, None)
}

pub fn test(
    project: &Project,
    package: &str,
    config: Option<String>,
    filter: &str,
    benchmark: bool,
) -> Result<Launch, Error> {
    if benchmark && config.is_some() {
        return Err("Use a test configuration only for tests.".into());
    }
    resolve_target(project, package, config, vec![], true, Some(filter))
}

fn resolve_target(
    project: &Project,
    package: &str,
    config: Option<String>,
    args: Vec<String>,
    skip_dotenv: bool,
    filter: Option<&str>,
) -> Result<Launch, Error> {
    let configured = config.is_some();
    let package = package_path(package)?;
    let dir = module_dir(project, &package)?;
    let target = in_module(&package, &dir);
    let key = config.clone().unwrap_or_else(|| package.clone());
    let saved = if let Some(id) = config {
        let stale = "The Go configuration changed. Refresh configurations and choose it again.";
        let file = RUN_FILES
            .into_iter()
            .find(|f| id.starts_with(f))
            .ok_or(stale)?;
        let mut matches = saved(project, file)?
            .into_iter()
            .filter(|(key, pkg, _)| key == &id && pkg == &package);
        let choice = matches.next().ok_or(stale)?.2;
        if matches.next().is_some() {
            return Err(
                "Duplicate Go configuration ID. Give each configuration a unique ID.".into(),
            );
        }
        choice
    } else {
        RunConfig::default()
    };
    if saved.include_system_env == Some(false) {
        return Err("The profiler inherits the IDE environment. Choose a configuration with system variables enabled.".into());
    }
    let is_test = saved.params.get("goKind").is_some_and(|k| k == "test");
    if configured && is_test != filter.is_some() {
        return Err("Choose a configuration of the correct Go run type.".into());
    }
    if is_test {
        let pattern = saved
            .params
            .get("pattern")
            .map(String::as_str)
            .unwrap_or_default();
        if filter != Some(pattern) || !saved.program_args()?.is_empty() {
            return Err(
                "This test configuration changed or has unsupported test binary arguments.".into(),
            );
        }
        let mut allowed = vec!["test"];
        allowed.extend(
            saved
                .params
                .get("toolArgs")
                .map(String::as_str)
                .unwrap_or_default()
                .split_whitespace(),
        );
        if !pattern.is_empty() {
            allowed.extend(["-run", pattern]);
        }
        if !saved.args.is_empty()
            && (saved.args.len() != allowed.len() + 1
                || !saved
                    .args
                    .iter()
                    .take(allowed.len())
                    .map(String::as_str)
                    .eq(allowed))
        {
            return Err("The test configuration has unsupported Go flags. Choose Tests and enter the filter explicitly.".into());
        }
    }
    let mut program_args = saved.program_args()?;
    program_args.extend(args);
    if target.ends_with(".go")
        || program_args.len() > 64
        || program_args.iter().any(|a| a.contains('\0'))
    {
        return Err("Choose a main package directory and up to 64 arguments.".into());
    }

    let flags = saved.flags(&project.root()?, &dir)?;
    let label = if saved.name.is_empty() {
        format!("go build {package}")
    } else {
        saved.name.clone()
    };
    let parallel = saved.allow_parallel;
    let env = environment(project, &dir, saved, skip_dotenv)?;
    Ok(Launch {
        package,
        dir,
        target,
        key,
        label,
        flags,
        parallel,
        args: program_args,
        env,
    })
}

fn environment(
    project: &Project,
    dir: &str,
    saved: RunConfig,
    skip_dotenv: bool,
) -> Result<BTreeMap<String, String>, Error> {
    let mut paths = saved.env_files;
    paths.retain(|p| !p.trim().is_empty());
    if !skip_dotenv {
        let local = format!("{dir}/.env");
        if dir != "." && project.exists(&local)? {
            paths.insert(0, local);
        } else if project.exists(".env")? {
            paths.insert(0, ".env".to_owned());
        }
    }
    let mut env = BTreeMap::new();
    for path in paths {
        // The SDK confines reads to this project, including symlink resolution.
        let data = project.read_bytes(&path).map_err(
            |_| "Check the environment file path. It must be readable inside this project.",
        )?;
        for pair in dotenvy::from_read_iter(&data[..]) {
            let (key, value) =
                pair.map_err(|_| "Check the .env file for invalid names or unclosed quotes.")?;
            env.insert(key, value);
        }
    }
    env.extend(saved.env);
    if env.values().any(|value| value.len() > 4096) {
        return Err("An environment value exceeds OpenIDEA’s 4 KiB limit.".into());
    }
    if env
        .keys()
        .any(|key| key.eq_ignore_ascii_case("OPENIDEA_GO_PROFILER_SESSION"))
    {
        return Err("OPENIDEA_GO_PROFILER_SESSION is reserved for profiling.".into());
    }
    if env.len() > 63 {
        return Err(
            "OpenIDEA allows 63 extra variables while profiling. Use a smaller environment file."
                .into(),
        );
    }
    Ok(env)
}
