use super::*;
use openidea_plugin::{RepositoryStatus, mock::MockHost};

#[test]
fn file_build_uses_the_module_and_effective_environment() {
    let mock = MockHost::install();
    mock.set_project_root(Some("/repo"));
    mock.add_file("svc/go.mod", "module test/svc");
    mock.add_file("svc/lib/a.go", "package lib");
    mock.add_file(".env", "A=root");
    mock.add_file("svc/.env", "A=module\nB=module");
    let project = mock.invocation().project().unwrap();
    let mut options: Options = serde_json::from_value(json!({
        "kind":"escape", "scope":"file", "file":"svc/lib/a.go",
        "dotenv":true, "env":"B=explicit;C=x=y\nD=other"
    }))
    .unwrap();
    let (cmd, dir, file) = escape_command(&project, &options).unwrap();
    assert_eq!(dir, "svc");
    assert_eq!(
        cmd.args,
        [
            "-C",
            "svc",
            "build",
            "-o",
            "/dev/null",
            "-gcflags=-m=2",
            "./lib"
        ]
    );
    let vars: BTreeMap<_, _> = cmd.env.into_iter().collect();
    assert_eq!(vars["A"], "module");
    assert_eq!(vars["B"], "explicit");
    assert_eq!(vars["C"], "x=y");
    let log = "# test/svc/lib\nlib/a.go:1:2: can inline A\nlib/b.go:2:3: moved to heap: b\n";
    assert_eq!(
        compiler_output(log, "/repo", &dir, Some(&file)),
        "# test/svc/lib\nsvc/lib/a.go:1:2: can inline A\n"
    );
    options.env = "not-a-key=private".into();
    assert!(escape_command(&project, &options).is_err());
    for path in [
        "../other.go",
        "/etc/test.go",
        "svc/lib/a_test.go",
        "svc/lib/x.go",
        "svc/./a.go",
        "vendor/x.go",
    ] {
        assert!(file_target(&project, path).is_err(), "{path}");
    }
}

#[test]
fn scopes_do_not_mix_subprojects_or_parse_hunks_as_filenames() {
    let mock = MockHost::install();
    mock.set_project_root(Some("/repo/app"));
    mock.add_file("go.mod", "module app");
    mock.add_file("worker/go.mod", "module worker");
    mock.add_file("worker/cmd/job.go", "package main");
    mock.add_file("vendor/other/go.mod", "module other");
    mock.set_vcs_status(Some(RepositoryStatus {
        root: "/repo".into(),
        ..Default::default()
    }));
    mock.set_vcs_reads(vec![],"",vec![],Some(
            "diff --git a/app/old.go b/app/worker/cmd/job.go\nrename to app/worker/cmd/job.go\n@@ -1 +1 @@\n+++ b/app/fake.go\ndiff --git a/elsewhere.go b/elsewhere.go\n+++ b/elsewhere.go\n".into()
        ));
    let project = mock.invocation().project().unwrap();
    let select = |scope: &str| {
        let options =
            serde_json::from_value(json!({"kind":"layout","scope":scope,"package":"./worker/cmd"}))
                .unwrap();
        Selection::from_options(&project, "/repo/app", &options).unwrap()
    };
    let changed = select("changed");
    assert_eq!(changed.files, BTreeSet::from(["worker/cmd/job.go".into()]));
    assert_eq!(changed.targets["worker"], BTreeSet::from(["./cmd".into()]));
    assert_eq!(
        select("tree").targets["worker"],
        BTreeSet::from(["./cmd/...".into()])
    );
    assert_eq!(
        select("project")
            .targets
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        [".", "worker"]
    );
}

const SOURCE: &str = "package p\ntype T struct {\n A byte\n B int64\n C byte\n}\n";
fn proposal(file: &str) -> Row {
    serde_json::from_value(json!({"Name":"T","File":file,"Line":2,"Column":6,"Size":24,
            "Proposed":16,"Padding":14,"Edit":{"Guard":"original","Files":["a.go","z.go"],"Offset":SOURCE.find(" A byte").unwrap(),
            "Before":" A byte\n B int64\n C byte\n","After":" B int64\n A byte\n C byte\n"}}))
    .unwrap()
}

#[test]
fn closing_the_parent_project_keeps_nested_inspections_and_edits() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    let mut analyzer = Analyzer::default();
    for root in ["/work", "/work/nested"] {
        mock.set_project_root(Some(root));
        mock.add_file("a.go", SOURCE);
        let project = mock.invocation().project().unwrap();
        let plan = || fixes::Plan::prepare(&project, root, &mut [proposal("a.go")]);
        analyzer.edits = plan();
        analyzer.inspections.push_back(plan());
        analyzer
            .highlighted
            .insert(format!("{root}/a.go"), root.into());
    }
    analyzer.project_closed("/work");
    assert_eq!(analyzer.edits.bytes(), SOURCE.len());
    assert_eq!(analyzer.inspections.len(), 1);
    assert_eq!(analyzer.inspections[0].root, "/work/nested");
    assert_eq!(analyzer.highlighted.len(), 1);
    assert_eq!(analyzer.highlighted["/work/nested/a.go"], "/work/nested");
    analyzer.project_closed("/work/nested");
    assert_eq!(analyzer.edits.bytes(), 0);
    assert!(analyzer.inspections.is_empty() && analyzer.highlighted.is_empty());
}

#[test]
fn layout_warnings_expire_on_edit_only_for_the_changed_file() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    let mut analyzer = Analyzer::default();
    for root in ["/work", "/other"] {
        mock.set_project_root(Some(root));
        mock.add_file("a.go", SOURCE);
        analyzer.publish(
            &mock.invocation().project().unwrap(),
            root,
            &BTreeSet::from(["a.go".into()]),
            &[proposal("a.go")],
        );
    }
    assert_eq!(mock.diagnostics().len(), 2);
    analyzer.handle_events(&[Event::DocumentChanged(openidea_plugin::DocumentChanged {
        project: Some("/work".into()),
        path: "a.go".into(),
        ..Default::default()
    })]);
    assert!(!mock.diagnostics().contains_key("/work/a.go"));
    assert!(mock.diagnostics().contains_key("/other/a.go"));
}

#[test]
fn batches_preflight_every_file_and_do_not_accept_webview_edits() {
    let mock =
        MockHost::install().with_capabilities(&["project.read", "project.write", "process:go"]);
    mock.set_project_root(Some("/work"));
    let project = mock.invocation().project().unwrap();
    mock.add_file("a.go", SOURCE);
    mock.add_file("z.go", SOURCE);
    mock.on_process("go", |args, _| {
        assert!(args.contains(&"-verify".to_string()));
        Ok(openidea_plugin::ProcessOutput {
            status: Some(0),
            stdout: "original\n".into(),
            stderr: String::new(),
        })
    });
    let mut rows = [proposal("a.go"), proposal("z.go")];
    let mut analyzer = Analyzer {
        edits: fixes::Plan::prepare(&project, "/work", &mut rows),
        ..Default::default()
    };
    let id = analyzer.edits.id.clone();
    analyzer.publish(
        &project,
        "/work",
        &BTreeSet::from(["a.go".into(), "z.go".into()]),
        &rows,
    );
    assert!(rows.iter().all(|row| row.editable));
    assert!(json!(rows)[0].get("Edit").is_none());
    assert!(
        serde_json::from_value::<crate::Request>(
            json!({"op":"apply","report":id,"rows":[0],"text":"change"})
        )
        .is_err()
    );
    assert!(analyzer.apply(&project, &id, &[0, 0]).is_err());
    assert!(analyzer.apply(&project, &id, &[0, 9]).is_err());
    mock.add_file("z.go", &format!("{SOURCE}// changed\n"));
    assert!(analyzer.apply(&project, &id, &[0, 1]).is_err());
    assert_eq!(project.read_file("a.go").unwrap(), SOURCE);
    mock.add_file("z.go", SOURCE);
    mock.answer_next_prompt(None);
    analyzer.apply(&project, &id, &[0, 1]).unwrap();
    assert_eq!(mock.diagnostics().len(), 2);
    assert_eq!(project.read_file("a.go").unwrap(), SOURCE);
    mock.on_process("go", |_, _| {
        Ok(openidea_plugin::ProcessOutput {
            status: Some(0),
            stdout: "changed\n".into(),
            stderr: String::new(),
        })
    });
    mock.answer_next_prompt(Some(&[]));
    assert!(analyzer.apply(&project, &id, &[0, 1]).is_err());
    assert_eq!(project.read_file("a.go").unwrap(), SOURCE);
    mock.on_process("go", |_, _| {
        Ok(openidea_plugin::ProcessOutput {
            status: Some(0),
            stdout: "original\n".into(),
            stderr: String::new(),
        })
    });
    mock.answer_next_prompt(Some(&[]));
    analyzer.apply(&project, &id, &[0, 1]).unwrap();
    assert!(mock.diagnostics().is_empty());
    for path in ["a.go", "z.go"] {
        assert!(
            project
                .read_file(path)
                .unwrap()
                .contains(" B int64\n A byte")
        );
    }
    assert!(analyzer.apply(&project, &id, &[0]).is_err());
}

#[test]
fn dirty_editor_and_missing_permission_both_stop_writes() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/work"));
    let project = mock.invocation().project().unwrap();
    mock.add_file("a.go", SOURCE);
    let mut analyzer = Analyzer {
        edits: fixes::Plan::prepare(&project, "/work", &mut [proposal("a.go")]),
        ..Default::default()
    };
    let id = analyzer.edits.id.clone();
    mock.answer_next_prompt(Some(&[]));
    assert!(matches!(
        analyzer.apply(&project, &id, &[0]),
        Err(Error::Denied(_))
    ));
    mock.open_editor("/work/a.go", "go", "unsaved", &[]);
    assert!(
        analyzer
            .apply(&project, &id, &[0])
            .unwrap_err()
            .to_string()
            .contains("unsaved")
    );
    assert_eq!(mock.editor_text(), "unsaved");
    assert_eq!(project.read_bytes("a.go").unwrap(), SOURCE.as_bytes());
}
