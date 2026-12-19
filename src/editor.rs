use crate::{Profiler, config, package_path, reply};
use openidea_plugin::{
    Decoration, Error, Invocation, Position, Project, Range, host,
    hover::{Hover, HoverProvider},
    language_features::{Document, GutterAction, LanguageFeatures},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    file: String,
    mode: String,
    name: String,
}

fn entry(line: &str, test: bool) -> Option<(&'static str, &str)> {
    let line = line.trim_start().strip_prefix("func")?;
    if !line.starts_with(char::is_whitespace) {
        return None;
    }
    let (name, args) = line.trim_start().split_once('(')?;
    let name = name.trim_end();
    if !test {
        return (name == "main" && args.trim_start().starts_with(')')).then_some(("app", name));
    }
    if !name.chars().all(|c| c == '_' || c.is_alphanumeric()) {
        return None;
    }
    for (prefix, mode) in [("Test", "test"), ("Benchmark", "benchmark")] {
        if let Some(tail) = name.strip_prefix(prefix)
            && !tail.starts_with(char::is_lowercase)
            && name != "TestMain"
        {
            return Some((mode, name));
        }
    }
    None
}

impl LanguageFeatures for Profiler {
    fn gutter_actions(&mut self, doc: &Document) -> Vec<GutterAction> {
        if !doc.path.ends_with(".go") || doc.text.len() > 2 << 20 {
            return vec![];
        }
        let test = doc.path.ends_with("_test.go");
        if !test
            && !doc
                .text
                .lines()
                .any(|s| s.split_whitespace().take(2).eq(["package", "main"]))
        {
            return vec![];
        }
        doc.text
            .lines()
            .enumerate()
            .filter_map(|(line, text)| {
                let (mode, name) = entry(text, test)?;
                Some(GutterAction {
                    line: line as u32,
                    icon: Some("profiler.svg".into()),
                    tooltip: format!("Profile {name}…"),
                    command: "profile".into(),
                    argument: Some(json!({"file":doc.path,"mode":mode,"name":name}).to_string()),
                })
            })
            .take(256)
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
    if !text
        .lines()
        .any(|line| entry(line, file.ends_with("_test.go")) == Some((&target.mode, &target.name)))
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
                    if project.exists(&candidate)? {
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
pub struct FunctionHovers(BTreeMap<String, FileHovers>);

struct FileHovers {
    revision: u32,
    functions: BTreeMap<(u32, u32), Hover>,
}

impl FunctionHovers {
    pub fn clear(&mut self) {
        self.0.clear();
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
        let file = self.hovers.0.get(&doc.path.replace('\\', "/"))?;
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
                hovers.0.insert(full, cache);
            }
            shown += decorations.len();
        }
    }
    let functions: usize = hovers.0.values().map(|f| f.functions.len()).sum();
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
    fn exact_entry_points() {
        assert_eq!(entry("func main() {", false), Some(("app", "main")));
        assert_eq!(
            entry("func TestWork(t *testing.T) {", true),
            Some(("test", "TestWork"))
        );
        assert_eq!(
            entry("func BenchmarkX(b *testing.B) {", true),
            Some(("benchmark", "BenchmarkX"))
        );
        for line in [
            "func Testhelper()",
            "func (a A) TestX()",
            "func TestMain(m *testing.M)",
            "// func TestX()",
        ] {
            assert_eq!(entry(line, true), None);
        }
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
