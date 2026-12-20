use super::{Analyzer, Row};
use crate::{nonce, reply};
use openidea_plugin::{
    Error, Project, Range, TextEdit, host,
    providers::{CodeAction, Document, Providers},
    text,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Edit {
    offset: usize,
    before: String,
    after: String,
    guard: String,
    files: Vec<String>,
}

struct Change {
    line: u32,
    name: String,
    file: String,
    edit: Edit,
}

// The webview gets an opaque report id and row numbers. It never supplies
// filenames, offsets or replacement text, even after a tab has been reopened.
#[derive(Default)]
pub(super) struct Plan {
    pub(super) id: String,
    pub(super) root: String,
    changes: BTreeMap<usize, Change>,
    originals: BTreeMap<String, String>,
}

impl Plan {
    pub(super) fn prepare(project: &Project, root: &str, rows: &mut [Row]) -> Self {
        let mut plan = Plan {
            id: nonce().to_string(),
            root: root.into(),
            ..Self::default()
        };
        let mut budget = 8 << 20;
        for (index, row) in rows.iter_mut().enumerate() {
            row.editable = false;
            let Some(edit) = row.edit.take() else {
                continue;
            };
            if row.injected || row.proposed >= row.size || !super::project_file(&row.file) {
                continue;
            }
            if !plan.originals.contains_key(&row.file) {
                let Ok(bytes) = project.read_bytes(&row.file) else {
                    continue;
                };
                if bytes.len() > budget || bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
                    continue;
                }
                let Ok(source) = String::from_utf8(bytes) else {
                    continue;
                };
                budget -= source.len();
                plan.originals.insert(row.file.clone(), source);
            }
            let source = &plan.originals[&row.file];
            if !valid_edit(source, &edit) {
                continue;
            }
            row.editable = true;
            plan.changes.insert(
                index,
                Change {
                    line: row.line.saturating_sub(1),
                    name: row.name.clone(),
                    file: row.file.clone(),
                    edit,
                },
            );
        }
        plan
    }

    pub(super) fn bytes(&self) -> usize {
        self.originals.values().map(String::len).sum()
    }

    pub(super) fn forget(&mut self, root: &str, file: &str) {
        if self.root == root && self.originals.remove(file).is_some() {
            self.changes.retain(|_, change| change.file != file);
        }
    }

    // A changed use can invalidate a proposal even if the declaration's
    // own buffer is unchanged. Check saved membership and bytes via Go, then
    // compare each editor buffer against disk before returning any edits.
    fn verify_packages<'a>(
        &self,
        project: &Project,
        edits: impl IntoIterator<Item = &'a Change>,
    ) -> Result<(), Error> {
        let mut guards = BTreeMap::new();
        for change in edits {
            let dir = super::parent(&change.file);
            guards.insert(dir, &change.edit);
        }
        let helper = format!("{}/layout.go", host::fs::plugin_dir()?);
        host::fs::write_bytes(&helper, include_bytes!("../../tools/layout.go"))?;
        let command = host::Command::new("go")
            .args(["run", &helper, "-verify"])
            .args(guards.keys().copied());
        let out = host::run_command(&command, Some(project), None)?;
        if out.status != Some(0)
            || !out
                .stdout
                .lines()
                .eq(guards.values().map(|edit| edit.guard.as_str()))
        {
            return Err(
                "The package changed or could not be verified. Save and analyze again.".into(),
            );
        }
        for (dir, edit) in guards {
            for name in &edit.files {
                let file = if dir == "." {
                    name.clone()
                } else {
                    format!("{dir}/{name}")
                };
                let bytes = project.read_bytes(&file)?;
                let text = std::str::from_utf8(&bytes).map_err(|_| Error::Stale)?;
                if project.read_file(&file)?.replace("\r\n", "\n") != text.replace("\r\n", "\n") {
                    return Err(format!(
                        "{file} contains unsaved changes. Save and analyze again."
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    fn verify(&self, project: &Project, file: &str) -> Result<(), Error> {
        let source = &self.originals[file];
        if project.read_bytes(file)? != source.as_bytes()
            || project.read_file(file)?.replace("\r\n", "\n") != source.replace("\r\n", "\n")
        {
            return Err(format!(
                "{file} has changed or contains unsaved edits. Save and analyze again."
            )
            .into());
        }
        Ok(())
    }
}

fn valid_edit(source: &str, edit: &Edit) -> bool {
    let sorted = |s: &str| {
        let mut lines: Vec<_> = s.split_inclusive('\n').map(str::to_owned).collect();
        lines.sort_unstable();
        lines
    };
    !edit.guard.is_empty()
        && !edit.files.is_empty()
        && edit
            .files
            .iter()
            .all(|f| f.ends_with(".go") && !f.contains(['/', '\\', ':']))
        && edit.offset > 0
        && source.as_bytes().get(edit.offset - 1) == Some(&b'\n')
        && source
            .get(edit.offset..)
            .is_some_and(|s| s.starts_with(&edit.before))
        && edit.before.ends_with('\n')
        && edit.before != edit.after
        && sorted(&edit.before) == sorted(&edit.after)
}

impl Analyzer {
    pub fn apply(&mut self, project: &Project, report: &str, rows: &[usize]) -> Result<(), Error> {
        let plan = &self.edits;
        if plan.id != report || plan.root != project.root()? || report.is_empty() {
            return Err("This preview expired. Run struct optimization again.".into());
        }
        let ids: BTreeSet<_> = rows.iter().copied().collect();
        if ids.is_empty() || ids.len() != rows.len() || ids.len() > 100 {
            return Err("Select 1–100 different suggestions.".into());
        }
        let mut groups: BTreeMap<&str, Vec<&Edit>> = BTreeMap::new();
        let mut names = Vec::new();
        for &index in &ids {
            let change = plan
                .changes
                .get(&index)
                .ok_or("That layout is preview-only. Analyze again.")?;
            names.push(format!(
                "{} ({})\n{}→\n{}",
                change.name, change.file, change.edit.before, change.edit.after
            ));
            groups.entry(&change.file).or_default().push(&change.edit);
        }
        let mut replacements = BTreeMap::new();
        for (path, mut changes) in groups {
            plan.verify(project, path)?;
            let mut source = plan.originals[path].clone();
            let count = changes.len();
            changes.sort_by_key(|e| std::cmp::Reverse(e.offset));
            let mut boundary = source.len();
            for edit in changes {
                let end = edit.offset + edit.before.len();
                if end > boundary {
                    return Err("Overlapping edits. Analyze again.".into());
                }
                source.replace_range(edit.offset..end, &edit.after);
                boundary = edit.offset;
            }
            replacements.insert(path, (source, count));
        }
        let body = format!(
            "Selected structs: {}. Files: {}. OpenIDEA writes each file separately. If a write fails, earlier changes remain.\n\nCheck positional literals in tests and other packages, serialization, reflection and unsafe access. Review the diff and run tests afterward.\n\n{}",
            rows.len(),
            replacements.len(),
            names.join("\n")
        );
        if !host::confirm("Reorder Go struct fields?", &body)? {
            return reply(json!({"applied":0}));
        }
        // Check the whole batch after the prompt, then each file immediately
        // before writing. OpenIDEA also refuses files with dirty editor buffers.
        plan.verify_packages(project, ids.iter().map(|id| &plan.changes[id]))?;
        for path in replacements.keys() {
            plan.verify(project, path)?;
        }
        let mut written = Vec::new();
        let mut applied = 0;
        let mut failure = None;
        for (path, (source, count)) in replacements {
            if let Err(error) = plan
                .verify(project, path)
                .and_then(|_| project.write_file(path, &source))
            {
                if written.is_empty() {
                    return Err(error);
                }
                // Rolling back on disk could overwrite a concurrent save. Report
                // completed writes and expire the preview just as on success.
                let reason = match error {
                    Error::Denied(_) => "Check whether the file is writable.".into(),
                    other => other.to_string(),
                };
                failure = Some(format!(
                    "Updated: {}. Stopped at {path}. {reason}",
                    written.join(", ")
                ));
                break;
            }
            written.push(path.to_owned());
            applied += count;
        }
        let root = std::mem::take(&mut self.edits).root;
        for path in written {
            self.clear_highlight(&format!("{root}/{path}"));
        }
        reply(json!({"applied":applied,"error":failure}))
    }
}

// Editor providers have a 50 ms budget. Only offer cached fixes against the
// exact saved document. Lazy resolution excludes previews and actions on save.
impl Providers for crate::Profiler {
    fn code_actions(&mut self, doc: &Document, selection: Range) -> Vec<CodeAction> {
        for plan in std::iter::once(&self.analysis.edits).chain(&self.analysis.inspections) {
            let Some(file) = super::relative(&plan.root, &doc.path) else {
                continue;
            };
            let Some(original) = plan.originals.get(&file) else {
                continue;
            };
            if original != &doc.text {
                return vec![];
            }
            return plan
                .changes
                .iter()
                .filter(|(_, c)| {
                    c.file == file && (selection.start.line..=selection.end.line).contains(&c.line)
                })
                .map(|(index, c)| CodeAction {
                    title: format!("Update struct ‘{}’ layout", c.name),
                    kind: Some("quickfix".into()),
                    preferred: false,
                    edits: vec![],
                    data: Some(format!("{}:{index}", plan.id)),
                })
                .collect();
        }
        vec![]
    }

    fn resolve_code_action(
        &mut self,
        doc: &Document,
        mut action: CodeAction,
    ) -> Result<CodeAction, Error> {
        let (id, index) = action
            .data
            .as_deref()
            .and_then(|s| s.split_once(':'))
            .ok_or(Error::Stale)?;
        let plan = std::iter::once(&self.analysis.edits)
            .chain(&self.analysis.inspections)
            .find(|p| p.id == id)
            .ok_or(Error::Stale)?;
        let change = plan
            .changes
            .get(&index.parse::<usize>().map_err(|_| Error::Stale)?)
            .ok_or(Error::Stale)?;
        if super::relative(&plan.root, &doc.path).as_ref() != Some(&change.file)
            || plan.originals.get(&change.file) != Some(&doc.text)
        {
            return Err(Error::Stale);
        }
        let edit = &change.edit;
        let message = format!(
            "Review the layout of {} in {}\n\n{}→\n{}\nCheck positional literals, serialization, reflection and unsafe access before applying.",
            change.name, change.file, edit.before, edit.after
        );
        if !host::confirm("Reorder Go struct fields?", &message)? {
            return Err(Error::Cancelled);
        }
        let project = host::project_of(&doc.path).ok_or(Error::Stale)?;
        if project.root()? != plan.root {
            return Err(Error::Stale);
        }
        plan.verify_packages(&project, [change])?;
        plan.verify(&project, &change.file)?;
        let range = Range::new(
            text::position(&doc.text, edit.offset),
            text::position(&doc.text, edit.offset + edit.before.len()),
        );
        action.edits = vec![(
            doc.path.clone(),
            vec![TextEdit {
                range,
                text: edit.after.clone(),
            }],
        )];
        action.data = None;
        // A confirmed workspace edit can reach disk without a separate file-saved event.
        self.analysis.clear_highlight(&doc.path);
        Ok(action)
    }
}
