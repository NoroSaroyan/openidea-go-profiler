use super::*;
use openidea_plugin::{HttpResponse, mock::MockHost};

fn send(mock: &MockHost, request: serde_json::Value) {
    Profiler::default()
        .handle(
            VIEW,
            ViewEvent::Message(request.to_string()),
            &mock.invocation(),
        )
        .unwrap();
}

fn last_response(mock: &MockHost) -> serde_json::Value {
    serde_json::from_str(&mock.view_messages().last().unwrap().1).unwrap()
}

#[test]
fn open_without_permissions() {
    let mock = MockHost::install().with_capabilities(&[]);
    Profiler::default()
        .run_command("show", &mock.invocation(), None)
        .unwrap();
    assert_eq!(mock.revealed_views(), [VIEW]);
    send(
        &mock,
        json!({"op":"service","kind":"cpu","port":6060,"seconds":5}),
    );
    assert_eq!(last_response(&mock)["denied"], true);
    send(&mock, json!({"op":"permissions"}));
    assert_eq!(mock.opened_permissions(), 1);
}

#[test]
fn selected_go_file_prefills_the_package_without_running_it() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.select_paths(&["/project/internal/api/handler.go"]);
    Profiler::default()
        .run_command("show", &mock.invocation(), None)
        .unwrap();
    assert_eq!(last_response(&mock)["package"], "./internal/api");
}

#[test]
fn service_capture_is_loopback_only_and_reassembles_binary() {
    let mock = MockHost::install().with_capabilities(&["net:127.0.0.1"]);
    mock.on_fetch(|req| {
        assert_eq!(
            req.url,
            "http://127.0.0.1:6060/debug/pprof/profile?seconds=10"
        );
        assert_eq!(req.method, "GET");
        Ok(HttpResponse {
            status: 200,
            body: vec![0xfe; 1_048_581],
            ..Default::default()
        })
    });
    send(
        &mock,
        json!({"op":"service","kind":"cpu","port":6060,"seconds":10}),
    );
    let mut result = Vec::new();
    for (i, (view, text)) in mock.view_messages().iter().enumerate() {
        let chunk: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(view, VIEW);
        assert_eq!(chunk["index"], i);
        assert_eq!(chunk["count"], 2);
        result.extend(STANDARD.decode(chunk["data"].as_str().unwrap()).unwrap());
    }
    assert_eq!(result, vec![0xfe; 1_048_581]);
}

#[test]
fn bad_requests_never_fetch() {
    let mock = MockHost::install();
    mock.on_fetch(|_| panic!("unexpected fetch"));
    for (kind, port, seconds) in [
        ("../", 80, 5),
        ("cpu", 0, 5),
        ("cpu", 6060, 31),
        ("heap", 65536, 1),
    ] {
        send(
            &mock,
            json!({"op":"service","kind":kind,"port":port,"seconds":seconds}),
        );
        assert!(last_response(&mock)["error"].is_string());
    }
    assert_eq!(
        service_url("heap", 6060, 10).unwrap(),
        "http://127.0.0.1:6060/debug/pprof/heap"
    );
    assert_eq!(
        service_url("heapgc", 6060, 10).unwrap(),
        "http://127.0.0.1:6060/debug/pprof/heap?gc=1"
    );
}

#[test]
fn live_session_is_project_scoped_and_commands_are_serialized() {
    let mock = MockHost::install().with_capabilities(&["project.read", "process:go"]);
    mock.set_project_root(Some("/project"));
    let mut plugin = Profiler::default();
    let mut event = |request| plugin.handle_request(request, &mock.invocation());
    event(Request::Launch {
        package: "./cmd/api".into(),
        args: vec!["hello world".into()],
    })
    .unwrap();
    assert_eq!(last_response(&mock)["live"]["target"], "./cmd/api");
    assert_eq!(mock.view_badges()[VIEW], "RUN");
    mock.set_project_root(Some("/other"));
    event(Request::Poll).unwrap();
    assert_eq!(last_response(&mock)["ended"], true);
    mock.set_project_root(Some("/project"));
    let capture = |kind: &str| Request::Snapshot { kind: kind.into() };
    assert!(event(capture("../bad")).is_err());
    event(capture("record")).unwrap();
    assert_eq!(last_response(&mock)["live"]["waiting"], true);
    assert!(event(capture("heap")).is_err());
    event(Request::Stop).unwrap();
    assert!(mock.view_badges().is_empty());
    assert!(event(capture("heap")).is_err());
}

#[test]
fn analyzer_checks_the_saved_package_and_reports_smaller_layout() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/workload");
    let out = std::process::Command::new("go")
        .args(["run", "../../tools/layout.go", "."])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let row = &report["rows"][0];
    assert_eq!(row["Name"], "Record");
    assert_eq!(row["Order"], json!(["Counter", "Flag", "Status"]));
    assert!(row["Size"].as_u64().unwrap() > row["Proposed"].as_u64().unwrap());
    let out = std::process::Command::new("go")
        .args([
            "build",
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-gcflags=-m",
            ".",
        ])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("escapes to heap"));
}

#[test]
fn benchmark_uses_separate_arguments_and_private_output() {
    let cmd = test_command(
        "heap",
        "pkg/x",
        "X -exec=anything",
        true,
        "/private dir/out",
    )
    .unwrap();
    assert_eq!(cmd.program, "go");
    assert_eq!(
        cmd.args,
        [
            "test",
            "-count=1",
            "-timeout=2m",
            "-o",
            "/dev/null",
            "-memprofile=/private dir/out",
            "-run=^$",
            "-bench=X -exec=anything",
            "./pkg/x",
        ]
    );
    for package in [
        "../x", "/tmp", "./...", "pkg/../x", "pkg//x", "pkg\\x", "x\n-exec", "",
    ] {
        assert!(test_command("cpu", package, "", false, "/private/out").is_err());
    }
    assert!(test_command("exec", ".", "", true, "/private/out").is_err());
}

#[test]
fn source_is_project_scoped_and_zero_based() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("go.mod", "module example.org/app");
    mock.add_file("pkg/x.go", "package pkg");
    for path in ["/project/pkg/x.go", "example.org/app/pkg/x.go"] {
        send(&mock, json!({"op":"source","path":path,"line":42}));
    }
    assert_eq!(
        mock.opened_locations(),
        vec![("/project/pkg/x.go".into(), 41, 0); 2]
    );
    for path in [
        "/project2/x.go",
        "/project/../x.go",
        "go.mod",
        "C:\\outside.go",
    ] {
        send(&mock, json!({"op":"source","path":path,"line":1}));
        assert!(last_response(&mock)["error"].is_string());
    }
    assert_eq!(mock.opened_locations().len(), 2);
}

#[test]
fn real_go_benchmark_writes_a_profile_without_a_test_binary() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/workload");
    let path = root.join(format!("cpu-{}.pprof", std::process::id()));
    let cmd = test_command(
        "cpu",
        ".",
        "^BenchmarkEncode$",
        true,
        path.to_str().unwrap(),
    )
    .unwrap();
    let out = std::process::Command::new(cmd.program)
        .args(cmd.args)
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let data = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(data.starts_with(&[0x1f, 0x8b]));
    assert!(!root.join("workload.test").exists());
}
