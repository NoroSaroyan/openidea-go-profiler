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
fn discover_main_packages_without_starting_go() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("go.mod", "module example.org/service");
    mock.add_file("main.go", "package main\nfunc main() {}");
    mock.add_file("cmd/api/main.go", "// API\npackage main\nfunc main() {}");
    mock.add_file("cmd/worker/go.mod", "module example.org/jobs");
    mock.add_file(
        "cmd/worker/main.go",
        "/* License */\npackage main\nfunc main() {}",
    );
    mock.add_file("lib/main.go", "// package main\npackage lib");
    mock.add_file("generate/main.go", "//go:build ignore\npackage main");
    mock.add_file("tool/serve.go", "package main\nfunc main() {}");
    mock.set_symbols(
        "/project",
        vec![openidea_plugin::SymbolInfo {
            name: "main".into(),
            kind: "function".into(),
            container: None,
            location: openidea_plugin::Location {
                path: "/project/tool/serve.go".into(),
                range: Default::default(),
            },
        }],
    );
    mock.add_file("testdata/main.go", "package main");
    mock.add_file("vendor/demo/main.go", "package main");
    mock.select_paths(&["/project/cmd/api/main.go"]);
    send(&mock, json!({"op":"discover"}));
    let response = last_response(&mock);
    assert_eq!(response["selected"], "./cmd/api");
    let targets = response["configurations"].as_array().unwrap();
    assert_eq!(targets.len(), 4);
    assert_eq!(targets[0]["package"], ".");
    assert_eq!(targets[1]["label"], "go build example.org/service/cmd/api");
    assert_eq!(targets[2]["package"], "./cmd/worker");
    assert_eq!(targets[2]["label"], "go build example.org/jobs");
    assert_eq!(targets[3]["package"], "./tool");
    assert!(mock.process_runs().is_empty());
}

#[test]
fn malformed_dotenv_does_not_launch_or_echo_values() {
    let mock = MockHost::install().with_capabilities(&["project.read", "process:go"]);
    mock.set_project_root(Some("/project"));
    mock.add_file(".env", "BROKEN='private-value");
    send(&mock, json!({"op":"launch","package":".","args":[]}));
    let response = last_response(&mock);
    assert!(
        response["error"]
            .as_str()
            .is_some_and(|s| s.contains(".env"))
    );
    assert!(!response.to_string().contains("private-value"));
    send(
        &mock,
        json!({"op":"launch","package":".","args":[], "skipDotenv":true}),
    );
    assert!(last_response(&mock)["live"].is_object());
}

#[test]
fn saved_go_configurations_resolve_arguments_and_environment_only_at_launch() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("services/api/go.mod", "module example.org/service");
    mock.add_file(
        "services/api/cmd/api/main.go",
        "package main\nfunc main() {}",
    );
    mock.add_file(".env", "APP_NAME=root\n");
    mock.add_file(
        "services/api/.env",
        "export APP_NAME='local server'\nPORT=1234\n",
    );
    mock.add_file("dev.env", "PORT=2345\nCOLOR=blue # development\n");
    mock.add_file(".openidea/run.local.toml", r#"
        [[configurations]]
        id = "user:api"
        name = "API (local)"
        kind = "go"
        command = "go"
        args = ["build", "./cmd/api"]
        params = { goKind = "build", module = "services/api", target = "./cmd/api", programArgv = '["--name", "two words"]' }
        env-files = ["dev.env"]
        env = { PORT = "3456", TOKEN = "private-value" }

        [[configurations]]
        kind = "go"
        command = "go"
        args = ["test", "."]
        params = { goKind = "test", target = "." }

        [[configurations]]
        name = "Build only"
        kind = "go"
        params = { goKind = "build", target = ".", runAfterBuild = "false" }
    "#);
    mock.add_file(
        ".openidea/run.toml",
        r#"
        [[configurations]]
        name = "Plain"
        kind = "go"
        command = "go"
        args = ["run", ".", "--trace"]
    "#,
    );
    send(&mock, json!({"op":"discover"}));
    let response = last_response(&mock);
    for private in ["private-value", "two words", "TOKEN", "local server"] {
        assert!(!response.to_string().contains(private));
    }
    let choices = response["configurations"].as_array().unwrap();
    assert_eq!(choices.len(), 3);
    assert_eq!(choices[0]["label"], "API (local)");
    assert_eq!(choices[0]["package"], "./services/api/cmd/api");
    let project = mock.invocation().project().unwrap();
    let id = |i: usize| Some(choices[i]["config"].as_str().unwrap().to_owned());
    let launch = config::resolve(
        &project,
        "./services/api/cmd/api",
        id(0),
        vec!["-v".into()],
        false,
    )
    .unwrap();
    assert_eq!(launch.dir, "services/api");
    assert_eq!(launch.target, "./cmd/api");
    assert_eq!(launch.args, ["--name", "two words", "-v"]);
    assert_eq!(launch.env["APP_NAME"], "local server");
    assert_eq!(launch.env["PORT"], "3456");
    assert_eq!(launch.env["TOKEN"], "private-value");
    assert_eq!(launch.env["COLOR"], "blue");
    let explicit =
        config::resolve(&project, "./services/api/cmd/api", id(0), vec![], true).unwrap();
    assert!(!explicit.env.contains_key("APP_NAME"));
    assert_eq!(explicit.env["COLOR"], "blue");
    assert_eq!(explicit.env["PORT"], "3456");
    assert!(config::resolve(&project, ".", id(0), vec![], false).is_err());
    let plain = config::resolve(&project, ".", id(1), vec![], false).unwrap();
    assert_eq!(plain.env["APP_NAME"], "root");
    assert_eq!(plain.args, ["--trace"]);
}

#[test]
fn imported_go_package_and_system_environment_setting_are_respected() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("go.mod", "module example.org/service");
    mock.add_file(
        ".openidea/run.toml",
        r#"
        [[configurations]]
        name = "Imported"
        kind = "go"
        params = { goKind = "build", scope = "package", target = "example.org/service/cmd/api" }
        include-system-env = false
    "#,
    );
    send(&mock, json!({"op":"discover"}));
    let response = last_response(&mock);
    let choice = &response["configurations"][0];
    assert_eq!(choice["package"], "./cmd/api");
    send(
        &mock,
        json!({"op":"launch","package":choice["package"],"config":choice["config"],"args":[]}),
    );
    assert!(
        last_response(&mock)["error"]
            .as_str()
            .unwrap()
            .contains("system variables")
    );
}

#[test]
fn launch_rejects_reserved_environment_and_missing_saved_config() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file(".env", "OPENIDEA_GO_PROFILER_SESSION=wrong");
    let project = mock.invocation().project().unwrap();
    assert!(config::resolve(&project, ".", None, vec![], false).is_err());
    assert!(config::resolve(&project, ".", Some("missing".into()), vec![], true).is_err());
    assert!(config::resolve(&project, "../other", None, vec![], false).is_err());
}

#[test]
fn discovery_denial_is_separate_from_launch_and_environment_values_stay_private() {
    let mock = MockHost::install().with_capabilities(&[]);
    mock.set_project_root(Some("/project"));
    send(&mock, json!({"op":"discover"}));
    let error = last_response(&mock);
    assert_eq!(error["discovery"], true);
    assert_eq!(error["denied"], true);

    let mock = mock.with_capabilities(&["project.read", "process:go"]);
    mock.add_file(".env", "FIRST=private-value\nSECOND=other\n");
    send(&mock, json!({"op":"launch","package":".","args":[]}));
    let response = last_response(&mock);
    assert_eq!(response["live"]["variables"], 2);
    assert!(!response.to_string().contains("private-value"));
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
        config: None,
        skip_dotenv: false,
    })
    .unwrap();
    assert_eq!(last_response(&mock)["live"]["target"], "./cmd/api");
    assert_eq!(mock.view_badges()[VIEW], "●");
    mock.set_project_root(Some("/other"));
    event(Request::Poll { restore: false }).unwrap();
    assert_eq!(last_response(&mock)["ended"], true);
    assert!(mock.view_badges().is_empty());
    mock.set_project_root(Some("/project"));
    event(Request::Poll { restore: true }).unwrap();
    assert_eq!(mock.view_badges()[VIEW], "●");
    let capture = |kind: &str| Request::Snapshot {
        session: None,
        kind: kind.into(),
    };
    assert!(event(capture("../bad")).is_err());
    event(capture("record")).unwrap();
    assert_eq!(last_response(&mock)["live"]["waiting"], true);
    assert!(event(capture("heap")).is_err());
    event(Request::Stop { session: None }).unwrap();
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
    assert_eq!(row["Name"], "localRecord");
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
            "-json",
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
    verify_workload(
        &String::from_utf8_lossy(&out.stdout),
        true,
        "^BenchmarkEncode$",
    )
    .unwrap();
    let data = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(data.starts_with(&[0x1f, 0x8b]));
    assert!(!root.join("workload.test").exists());
}

#[test]
fn benchmark_results_can_span_two_go_json_events() {
    let output =
        |name: &str, text: &str| json!({"Action":"output","Test":name,"Output":text}).to_string();
    let name = "BenchmarkEncode";
    let prefix = output(name, "BenchmarkEncode-10    \t");
    let result = output(name, "  375493\t       283.6 ns/op\n");
    let ran = |log: &str| verify_workload(log, true, name).is_ok();
    assert!(ran(&format!("{prefix}\n{result}")));
    assert!(!ran(&prefix));
    assert!(!ran(&result));
    assert!(!ran(&format!(
        "{}\n{result}",
        output(name, "BenchmarkEncode\n")
    )));
    assert!(!ran(&format!(
        "{prefix}\n{}",
        output("BenchmarkOther", "123 ns/op\n")
    )));
    assert!(!ran(&format!("{prefix}\n{}", output(name, "0\t0 ns/op\n"))));
    assert!(!ran(&format!(
        "{prefix}\n{}\n{result}",
        output(name, "skipped\n")
    )));
}

#[test]
fn test_profiles_require_workload_evidence() {
    let events = |action: &str, name: &str| json!({"Action":action,"Test":name}).to_string();
    for bench in [true, false] {
        assert!(verify_workload(&events("pass", ""), bench, "").is_err());
        assert!(verify_workload(&events("skip", "TestIgnored"), bench, "").is_err());
    }
    assert!(verify_workload(&events("pass", "TestA"), false, "TestA/missing").is_err());
    assert!(verify_workload(&events("pass", "TestA/success"), false, "TestA/success").is_ok());
    assert!(verify_workload(&events("run", "BenchmarkX"), true, ".").is_err());
}

#[test]
fn settings_control_runtime_and_test_sampling() {
    let mock = MockHost::install();
    let default = rates::Rates::read().unwrap();
    assert_eq!(
        (default.memory, default.block, default.mutex),
        (524288, 10000, 10)
    );
    mock.set_setting("blockRate", "25");
    mock.set_setting("mutexFraction", "12");
    mock.set_setting("memoryRate", "4096");
    let r = rates::Rates::read().unwrap();
    assert_eq!(r.flag("heap").unwrap(), "-memprofilerate=4096");
    assert_eq!(r.flag("mutex").unwrap(), "-mutexprofilefraction=12");
    assert_eq!(r.flag("block").unwrap(), "-blockprofilerate=25");
    mock.set_setting("memoryRate", "-1");
    assert!(rates::Rates::read().is_err());
}

#[test]
fn history_is_opt_in_bounded_hideable_and_project_scoped() {
    let mock = MockHost::install().with_capabilities(&["storage"]);
    assert!(history::save("/p", "a", None, b"a").is_err());
    mock.set_setting("retainProfiles", "true");
    let first = history::save("/p", "a", None, b"first").unwrap();
    assert!(history::get("/p2", &first.id).is_err());
    let other = history::save("/p:child", "b", None, b"other").unwrap();
    for i in 0..20 {
        history::save("/p", "a", Some("run"), &[i]).unwrap();
    }
    let entries = history::list("/p").unwrap();
    assert_eq!(entries.len(), 20);
    assert!(history::get("/p", &first.id).is_err());
    history::hide("/p", &entries[0].id).unwrap();
    let (meta, data) = history::get("/p", &entries[0].id).unwrap();
    assert!(meta.hidden);
    assert_eq!(data, [19]);
    history::clear("/p").unwrap();
    assert!(history::list("/p").unwrap().is_empty());
    assert_eq!(history::get("/p:child", &other.id).unwrap().1, b"other");
}

#[test]
fn saved_targets_never_widen_or_silently_drop_build_steps() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/p"));
    let project = mock.invocation().project().unwrap();
    for (extra, ok) in [
        ("args=['run','./main.go']", false),
        ("args=['run','.']\nbefore-launch=[{kind='build'}]", false),
        ("params={target='.', toolArgs='-toolexec=other'}", false),
        (
            "params={target='.', toolArgs='-tags smoke,fast -race'}",
            true,
        ),
        ("params={target='.'}\ncwd='different'", false),
    ] {
        mock.add_file(
            ".openidea/run.toml",
            &format!("[[configurations]]\nid='one'\nkind='go'\ncommand='go'\n{extra}"),
        );
        let result = config::resolve(
            &project,
            ".",
            Some(".openidea/run.toml:one".into()),
            vec![],
            true,
        );
        assert_eq!(result.is_ok(), ok, "{extra}");
        if ok {
            assert_eq!(result.unwrap().flags, ["-tags=smoke,fast", "-race"]);
        }
    }
}

#[test]
fn test_configuration_keeps_filter_flags_and_explicit_environment() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/p"));
    mock.add_file(".env", "HIDDEN=automatic");
    mock.add_file(
        ".openidea/run.toml",
        r#"
        [[configurations]]
        id="unit"
        name="Unit"
        kind="go"
        command="go"
        args=["test","-tags=small","-run","^TestFoo$","."]
        params={ goKind="test", target=".", pattern="^TestFoo$", toolArgs="-tags=small" }
        env={ FLAVOR="test" }
    "#,
    );
    let project = mock.invocation().project().unwrap();
    let id = || Some(".openidea/run.toml:unit".to_string());
    let saved = config::test(&project, ".", id(), "^TestFoo$", false).unwrap();
    assert_eq!(saved.env.len(), 1);
    assert_eq!(saved.env["FLAVOR"], "test");
    assert_eq!(saved.flags, ["-tags=small"]);
    assert!(config::test(&project, ".", id(), "", false).is_err());
    assert!(config::test(&project, ".", id(), "^TestFoo$", true).is_err());
    assert!(config::resolve(&project, ".", id(), vec![], true).is_err());
}

#[test]
fn request_tokens_do_not_leak_into_later_messages() {
    let mock = MockHost::install();
    send(&mock, json!({"op":"bogus","token":1234}));
    assert_eq!(last_response(&mock)["token"], 1234);
    send(&mock, json!({"op":"bogus"}));
    assert!(last_response(&mock).get("token").is_none());
}
