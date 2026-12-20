use crate::{Profiler, config, package_path, reply};
use openidea_plugin::{
    Decoration, Error, Invocation, Position, Project, Range, host,
    hover::{Hover, HoverProvider},
    language_features::{Document, GutterAction, LanguageFeatures},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

mod syntax;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    file: String,
    mode: String,
    name: String,
}

impl LanguageFeatures for Profiler {
    fn gutter_actions(&mut self, doc: &Document) -> Vec<GutterAction> {
        syntax::entries(&doc.path, &doc.text)
            .into_iter()
            .map(|(line, mode, name)| GutterAction {
                line,
                icon: Some("profiler.svg".into()),
                tooltip: format!("Profile {name}…"),
                command: "profile".into(),
                argument: Some(json!({"file":doc.path,"mode":mode,"name":name}).to_string()),
            })
            .collect()
    }
}

pub fn select(ctx: &Invocation, arg: &str) -> Result<(), Error> {
    let target: Target = serde_json::from_str(arg).map_err(|_| "Invalid Go entry point.")?;
    let project = ctx.project().ok_or("Open a Go project first.")?;
    let file = config::relative(&project.root()?, &target.file)
        .ok_or("The entry point is outside this project.")?;
    let package = package_path(config::parent(&file))?;
    let text = project.read_file(&file)?;
    if !syntax::entries(&file, &text)
        .iter()
        .any(|(_, mode, name)| *mode == target.mode && name == &target.name)
    {
        return Err("This entry point has changed. Refresh the editor.".into());
    }
    reply(
        json!({"package":package,"file":file,"mode":target.mode,"filter":format!("^{}$",target.name)}),
    )
}

pub struct Sources {
    root: String,
    modules: Vec<(String, String)>,
    incomplete: bool,
}

impl Sources {
    // The webview uses these prefixes to choose a project frame. Navigation
    // still resolves the path against the current files and checks the symbol.
    pub fn module_names(&self) -> Vec<&str> {
        self.modules.iter().map(|(name, _)| name.as_str()).collect()
    }

    pub fn new(project: &Project) -> Result<Self, Error> {
        let root = project.root()?.replace('\\', "/");
        let paths = project.find_files("**/go.mod", 129).unwrap_or_default();
        let incomplete = paths.len() > 128;
        let mut dirs = BTreeSet::from([".".to_owned()]);
        for path in paths.into_iter().take(128) {
            if let Some(file) = config::relative(&root, &path)
                && !file.split('/').any(|p| p == "vendor" || p.starts_with('.'))
            {
                dirs.insert(config::parent(&file).to_owned());
            }
        }
        let modules = dirs
            .into_iter()
            .filter_map(|dir| Some((config::module_name(project, &dir)?, dir)))
            .collect();
        Ok(Self {
            root,
            modules,
            incomplete,
        })
    }

    pub fn resolve(&self, project: &Project, path: &str) -> Result<String, Error> {
        let normalized = path.replace('\\', "/");
        let local = config::relative(&self.root, &normalized);
        let path = local
            .as_deref()
            .unwrap_or(&normalized)
            .strip_prefix("./")
            .unwrap_or(local.as_deref().unwrap_or(&normalized));
        if !path.ends_with(".go")
            || path.len() > 2048
            || path.contains(':')
            || path.chars().any(char::is_control)
            || path.split('/').any(|p| matches!(p, "" | ".." | "."))
        {
            return Err("No Go source inside this project matches the location.".into());
        }
        let mut matches = BTreeSet::new();
        if project.exists(path)? {
            matches.insert(path.to_owned());
        }
        if local.is_none() {
            for (name, dir) in &self.modules {
                if let Some(rest) = path.strip_prefix(&format!("{name}/")) {
                    if self.incomplete {
                        return Err("Too many modules to map a trimmed path reliably.".into());
                    }
                    let candidate = if dir == "." {
                        rest.to_owned()
                    } else {
                        format!("{dir}/{rest}")
                    };
                    if self
                        .owning_module(&candidate)
                        .is_some_and(|(_, owner)| owner == dir)
                        && project.exists(&candidate)?
                    {
                        matches.insert(candidate);
                    }
                }
            }
        }
        match matches.len() {
            1 => Ok(matches.pop_first().unwrap()),
            0 => Err(
                "The sampled file isn’t in this project. Check the build and source revision."
                    .into(),
            ),
            _ => Err(
                "Multiple project files match this trimmed source path. Open an untrimmed profile."
                    .into(),
            ),
        }
    }

    fn owning_module(&self, file: &str) -> Option<&(String, String)> {
        self.modules
            .iter()
            .filter(|(_, dir)| *dir == "." || file.starts_with(&format!("{dir}/")))
            .max_by_key(|(_, dir)| if dir == "." { 0 } else { dir.len() })
    }

    // Dumps and pprof have no source revision. Refuse an unsaved buffer, a
    // missing line or an apparent change of package, receiver or function.
    pub fn check_frame(
        &self,
        project: &Project,
        file: &str,
        line: u32,
        symbol: &str,
    ) -> Result<(), Error> {
        let changed =
            "This stack doesn’t match the saved Go source. Check the build and capture again.";
        if symbol.len() > 4096
            || symbol.chars().any(char::is_control)
            || project.stat(file).is_ok_and(|s| s.size > 2 << 20)
        {
            return Err(changed.into());
        }
        let bytes = project.read_bytes(file)?;
        if bytes.len() > 2 << 20 || !is_saved(project, file, &bytes) {
            return Err(changed.into());
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| changed)?;
        let import = self.owning_module(file).map(|(module, dir)| {
            let path = file.strip_prefix(&format!("{dir}/")).unwrap_or(file);
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            if folder.is_empty() {
                module.clone()
            } else {
                format!("{module}/{folder}")
            }
        });
        if !syntax::matches(text, file, line, symbol, import.as_deref()) {
            return Err(changed.into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    path: String,
    line: u32,
    label: String,
    detail: String,
    revision: Option<u32>,
    declaration: Option<Declaration>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    line: u32,
    column: u32,
    name: String,
}

// Go token positions use byte columns, whereas the editor uses UTF-16.
impl Declaration {
    fn range(&self, lines: &[&str]) -> Option<Range> {
        let line = self.line.checked_sub(1)?;
        let text = lines.get(line as usize)?;
        let byte = self.column.checked_sub(1)? as usize;
        let identifier = |c: char| c == '_' || c.is_alphanumeric();
        let suffix = text.get(byte..)?.strip_prefix(&self.name)?;
        if self.name.is_empty()
            || self.name.len() > 256
            || !self.name.chars().all(identifier)
            || text[..byte].ends_with(identifier)
            || suffix.starts_with(identifier)
        {
            return None;
        }
        let start = text[..byte].encode_utf16().count() as u32;
        let end = start + self.name.encode_utf16().count() as u32;
        Some(Range::new(
            Position::new(line, start),
            Position::new(line, end),
        ))
    }
}

#[derive(Default)]
pub struct FunctionHovers {
    root: String,
    files: BTreeMap<String, FileHovers>,
}

struct FileHovers {
    revision: u32,
    functions: BTreeMap<(u32, u32), Hover>,
}

impl FunctionHovers {
    pub fn clear(&mut self) {
        self.files.clear();
        self.root.clear();
    }

    pub fn project_closed(&mut self, root: &str) {
        if self.root == root {
            self.clear();
        }
    }
}

impl FileHovers {
    fn add(&mut self, mark: &Mark, lines: &[&str]) {
        let Some(range) = mark.declaration.as_ref().and_then(|d| d.range(lines)) else {
            return;
        };
        let hover = self
            .functions
            .entry((range.start.line, range.start.character))
            .or_insert_with(|| Hover::new("**Go escape analysis**\n").range(range));
        // Indent source-derived text as code, including every flow line.
        // Compiler messages may contain Markdown copied from literals.
        let mut detail = format!(
            "\n    Line {} · {}\n",
            mark.line,
            mark.label.replace(['\r', '\n'], " ")
        );
        for line in mark.detail.replace('\r', "\n").lines() {
            detail.push_str("    ");
            detail.push_str(line);
            detail.push('\n');
        }
        if hover.markdown.len() + detail.len() < 32 << 10 {
            hover.markdown.push_str(&detail);
        } else if !hover.markdown.ends_with("See the full report.\n") {
            hover.markdown.push_str("\nSee the full report.\n");
        }
    }
}

impl HoverProvider for Profiler {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        // Never start Go or call the filesystem on an editor request.
        let file = self.hovers.files.get(&doc.path.replace('\\', "/"))?;
        let (_, hover) = file
            .functions
            .range(..=(at.line, at.character))
            .next_back()?;
        let range = hover.range.as_ref()?;
        if range.start.line != at.line
            || at.character >= range.end.character
            || doc.text.len() > 2 << 20
            || crc32fast::hash(doc.text.as_bytes()) != file.revision
        {
            return None;
        }
        Some(hover.clone())
    }
}

pub fn is_saved(project: &Project, file: &str, bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    project.read_file(file).is_ok_and(|buffer| {
        buffer == text || buffer.replace("\r\n", "\n") == text.replace("\r\n", "\n")
    })
}

pub fn annotate(
    project: &Project,
    items: Vec<Mark>,
    hovers: &mut FunctionHovers,
) -> Result<(), Error> {
    hovers.clear();
    host::clear_decorations("go-metrics")?;
    if items.is_empty() {
        return Ok(());
    }
    if items.len() > 1000 {
        return Err("Too many editor annotations.".into());
    }
    let requested = items.len();
    let sources = Sources::new(project)?;
    hovers.root.clone_from(&sources.root);
    let mut groups = BTreeMap::<String, Vec<Mark>>::new();
    for item in items {
        if item.line > 0 && item.label.len() <= 256 && item.detail.len() <= 8192 {
            groups.entry(item.path.clone()).or_default().push(item);
        }
    }
    let mut shown = 0;
    for (path, marks) in groups.into_iter().take(128) {
        let Ok(file) = sources.resolve(project, &path) else {
            continue;
        };
        let Ok(bytes) = project.read_bytes(&file) else {
            continue;
        };
        if bytes.len() > 2 << 20 {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let revision = crc32fast::hash(&bytes);
        if marks
            .iter()
            .any(|m| m.revision.is_some_and(|v| v != revision))
            || !is_saved(project, &file, &bytes)
        {
            continue;
        }
        let full = format!("{}/{file}", sources.root.trim_end_matches('/'));
        let lines: Vec<_> = text.lines().collect();
        let mut cache = FileHovers {
            revision: if text.contains("\r\n") {
                crc32fast::hash(text.replace("\r\n", "\n").as_bytes())
            } else {
                revision
            },
            functions: BTreeMap::new(),
        };
        let decorations: Vec<_> = marks
            .into_iter()
            .filter_map(|m| {
                let line = m.line - 1;
                let source = lines.get(line as usize)?;
                if m.revision.is_some() {
                    cache.add(&m, &lines);
                }
                let end = source.encode_utf16().count() as u32;
                let start = end - source.trim_start().encode_utf16().count() as u32;
                Some(Decoration {
                    range: Range::new(Position::new(line, start), Position::new(line, end)),
                    style: "highlight".into(),
                    hover: Some(m.detail),
                    after: Some(format!("  {}", m.label)),
                })
            })
            .collect();
        if !decorations.is_empty() {
            host::set_decorations(&full, "go-metrics", &decorations)?;
            if !cache.functions.is_empty() {
                hovers.files.insert(full, cache);
            }
            shown += decorations.len();
        }
    }
    let functions: usize = hovers.files.values().map(|f| f.functions.len()).sum();
    reply(json!({"annotated":shown,"functions":functions,"skipped":requested-shown}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    #[test]
    fn method_range_uses_utf16_and_checks_the_whole_identifier() {
        let prefix = "func (𐐀 Δ) ";
        let method = Declaration {
            line: 1,
            column: prefix.len() as u32 + 1,
            name: "𐐀Run".into(),
        };
        let range = method.range(&["func (𐐀 Δ) 𐐀Run() {}"]).unwrap();
        assert_eq!(range.start.character, prefix.encode_utf16().count() as u32);
        assert_eq!(range.end.character, range.start.character + 5);
        assert!(method.range(&["func (𐐀 Δ) 𐐀RunMore() {}"]).is_none());
        assert!(method.range(&["func (𐐀 Δ) Other() {}"]).is_none());
    }

    #[test]
    fn gutter_requires_go_entry_point_declarations_and_test_signatures() {
        let gutter = |name: &str, text: &str| {
            Profiler::default()
                .gutter_actions(&Document {
                    path: format!("/p/{name}"),
                    language: "go".into(),
                    text: text.to_owned(),
                    version: 1,
                })
                .into_iter()
                .map(|g| (g.line, g.tooltip))
                .collect::<Vec<_>>()
        };
        let app = "\u{feff}package main\r\nimport (\"fmt\")\r\n/*\r\nfunc main() {}\r\n*/\r\nfunc /*📚*/ main( ) { fmt.Println(\"ok\") }\r\n";
        assert_eq!(gutter("main.go", app), [(5, "Profile main…".to_owned())]);
        assert!(
            gutter(
                "main.go",
                "package lib\nvar src = `\npackage main\nfunc main() {}\n`"
            )
            .is_empty()
        );
        assert!(gutter("main.go", "package main\nfunc main() int {return 1}").is_empty());
        let tests = r#"package books_test
import t "testing"
func TestWork(
    c *t.T,
) {}
func BenchmarkX(*t.B) {}
func TestMain(m *t.M) {}
func Testhelper(x *t.T) {}
func (a A) TestX(t *t.T) {}
func TestPair(a,b *t.T) {}
func TestNoArgs() {}
func TestWrong(b *t.B) {}
func BenchmarkWrong(x *t.T) {}
func TestResult(t *t.T) error {return nil}
func TestGeneric[X any](t *t.T) {}
const code = `
func TestFake(t *t.T) {}
`
func TestMain(t *t.T) {}
"#;
        assert_eq!(
            gutter("app_test.go", tests),
            [
                (2, "Profile TestWork…".to_owned()),
                (5, "Profile BenchmarkX…".to_owned()),
                (18, "Profile TestMain…".to_owned())
            ]
        );
        assert!(gutter("app.go", tests).is_empty());
        assert!(gutter("app_test.go", app).is_empty());
        assert_eq!(
            gutter(
                "pkg_test.go",
                "package pkg\nimport . \"testing\"\nfunc Test(*T) {}"
            )
            .len(),
            1
        );
    }

    #[test]
    fn gutter_action_rechecks_the_current_declaration_before_selecting() {
        let mock = MockHost::install().with_capabilities(&["project.read"]);
        mock.set_project_root(Some("/p"));
        let arg = r#"{"file":"/p/run_test.go","mode":"test","name":"TestRun"}"#;
        for text in [
            "package run\n/*\nfunc TestRun(t *testing.T) {}\n*/\n",
            "package run\nfunc TestRun(t *testing.M) {}\n",
            "package run\nfunc (q Q) TestRun(t *testing.T) {}\n",
        ] {
            mock.add_file("run_test.go", text);
            assert!(select(&mock.invocation(), arg).is_err());
        }
        assert!(mock.view_messages().is_empty());
        mock.add_file(
            "run_test.go",
            "package run\nimport (\"testing\")\nfunc TestRun(t *testing.T) {}",
        );
        select(&mock.invocation(), arg).unwrap();
        assert!(mock.view_messages().last().unwrap().1.contains("^TestRun$"));
    }
    #[test]
    fn module_mapping_requires_a_unique_file() {
        let mock = MockHost::install().with_capabilities(&["project.read"]);
        mock.set_project_root(Some("/p"));
        mock.add_file("lib/go.mod", "module example.org/lib\n");
        mock.add_file("lib/main.go", "package main");
        let project = mock.invocation().project().unwrap();
        let sources = Sources::new(&project).unwrap();
        assert_eq!(
            sources
                .resolve(&project, "example.org/lib/main.go")
                .unwrap(),
            "lib/main.go"
        );
        mock.add_file("example.org/lib/main.go", "package main");
        assert!(
            sources
                .resolve(&project, "example.org/lib/main.go")
                .is_err()
        );
        assert!(sources.resolve(&project, "/other/lib/main.go").is_err());
        assert!(sources.resolve(&project, "../lib/main.go").is_err());
    }
}
