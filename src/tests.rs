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
    let mut plugin = Profiler::default();
    plugin
        .activate(&mock.context("norosaroyan.go-profiler"))
        .unwrap();
    assert!(mock.subscriptions().is_empty());
    plugin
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
fn leak_detective_command_opens_the_tool_without_launching_a_capture() {
    let mock = MockHost::install().with_capabilities(&[]);
    Profiler::default()
        .run_command("leaks", &mock.invocation(), None)
        .unwrap();
    assert_eq!(mock.revealed_views(), [VIEW]);
    assert_eq!(last_response(&mock), json!({"tool":"leaks"}));
    assert!(mock.process_runs().is_empty());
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
    assert_eq!(response["root"], "/project");
    assert_eq!(
        response["modules"],
        json!(["example.org/service", "example.org/jobs"])
    );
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
    // One sample type and a string table crossing the bridge chunk boundary.
    let mut bytes = b"\x0a\x04\x08\x01\x10\x02\x32\x00\x32\x03cpu\x32\x02ns\x32".to_vec();
    prost::encoding::encode_varint(1 << 20, &mut bytes);
    bytes.resize(bytes.len() + (1 << 20), b'x');
    let body = bytes.clone();
    mock.on_fetch(move |req| {
        assert_eq!(
            req.url,
            "http://127.0.0.1:6060/debug/pprof/profile?seconds=10"
        );
        assert_eq!(req.method, "GET");
        Ok(HttpResponse {
            status: 200,
            body: body.clone(),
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
    assert_eq!(result, bytes);
}

#[test]
fn service_dumps_use_the_fixed_debug_endpoint_and_bypass_retention() {
    let mock = MockHost::install().with_capabilities(&["net:127.0.0.1", "storage", "project.read"]);
    mock.set_setting("retainProfiles", "true");
    mock.set_project_root(Some("/p"));
    let dump = "goroutine 44 [chan receive]:\nmain.wait()\n\tq.go:9\n";
    mock.on_fetch(move |req| {
        assert_eq!(
            req.url,
            "http://127.0.0.1:6060/debug/pprof/goroutine?debug=2"
        );
        assert_eq!(req.method, "GET");
        Ok(HttpResponse {
            status: 200,
            body: dump.as_bytes().to_owned(),
            ..Default::default()
        })
    });
    let request =
        json!({"op":"service","kind":"goroutinedump","port":6060,"seconds":10,"token":42});
    send(&mock, request.clone());
    assert_eq!(
        last_response(&mock),
        json!({"dump":dump,"session":null,"token":42})
    );
    assert!(history::list("/p").unwrap().is_empty());
    for data in [
        b"private-value".to_vec(),
        b"goroutine 8 [select]:\n\xff".to_vec(),
        b"goroutine 5 [sleep]:\n\0".to_vec(),
        vec![b'x'; (2 << 20) + 1],
    ] {
        mock.on_fetch(move |_| {
            Ok(HttpResponse {
                status: 200,
                body: data.clone(),
                ..Default::default()
            })
        });
        send(&mock, request.clone());
        let response = last_response(&mock);
        assert!(response["error"].is_string());
        assert!(response["dump"].is_null());
        assert!(!response.to_string().contains("private-value"));
        assert!(history::list("/p").unwrap().is_empty());
    }
}

#[test]
fn text_from_a_binary_endpoint_or_import_never_enters_history() {
    use std::io::Write;
    let mock = MockHost::install().with_capabilities(&["net:127.0.0.1", "storage", "project.read"]);
    mock.set_setting("retainProfiles", "true");
    mock.set_project_root(Some("/p"));
    let dump = b"goroutine 44 [chan receive]:\nmain.private(0x10)\n\tq.go:9\n";
    let gzip = |bytes: &[u8]| {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    };
    let profile = gzip(b"\x0a\x04\x08\x01\x10\x02\x32\x00\x32\x03cpu\x32\x02ns");
    profile::check_transfer(&profile).unwrap();
    for data in [
        dump.to_vec(),
        gzip(dump),
        b"<html>private</html>".to_vec(),
        [profile.as_slice(), dump].concat(),
        [profile.as_slice(), &gzip(dump)].concat(),
    ] {
        let encoded = STANDARD.encode(&data);
        mock.on_fetch(move |_| {
            Ok(HttpResponse {
                status: 200,
                body: data.clone(),
                ..Default::default()
            })
        });
        for request in [
            json!({"op":"service","kind":"goroutine","port":6060,"seconds":10}),
            json!({"op":"import","name":"wrong.pprof","index":0,"count":1,"data":encoded}),
        ] {
            send(&mock, request);
            let response = last_response(&mock);
            assert!(history::list("/p").unwrap().is_empty());
            assert!(response["error"].is_string());
            assert!(response["data"].is_null());
            assert!(!response.to_string().contains("private"));
        }
    }
}

#[test]
fn incomplete_imports_cannot_resume_after_a_count_change_or_purge() {
    let mock = MockHost::install().with_capabilities(&["storage", "project.read"]);
    mock.set_setting("retainProfiles", "true");
    mock.set_project_root(Some("/p"));
    let mut plugin = Profiler::default();
    let mut bytes = b"\x0a\x04\x08\x01\x10\x02\x32\x00\x32\x03cpu\x32\x02ns\x32".to_vec();
    prost::encoding::encode_varint(256 << 10, &mut bytes);
    bytes.resize(bytes.len() + (256 << 10), b'x');
    let (a, b) = bytes.split_at(256 << 10);
    let import = |index, count| Request::Import {
        name: "test.pprof".into(),
        index,
        count,
        data: STANDARD.encode(if index == 0 { a } else { b }),
    };
    let mut event = |request| plugin.handle_request(request, &mock.invocation());
    event(import(0, 3)).unwrap();
    assert!(event(import(1, 2)).is_err());
    event(import(0, 2)).unwrap();
    event(Request::Purge).unwrap();
    assert!(event(import(1, 2)).is_err());
    assert!(history::list("/p").unwrap().is_empty());
    event(import(0, 2)).unwrap();
    event(import(1, 2)).unwrap();
    assert_eq!(history::list("/p").unwrap().len(), 1);
}

#[test]
fn pending_imports_are_bounded_and_isolated_by_project_and_token() {
    let mock = MockHost::install().with_capabilities(&["storage", "project.read"]);
    mock.set_setting("retainProfiles", "true");
    let mut plugin = Profiler::default();
    let data = STANDARD.encode(vec![1; IMPORT_CHUNK]);
    let start = |plugin: &mut Profiler, root: &str, token| {
        mock.set_project_root(Some(root));
        let body = json!({"op":"import","token":token,"name":"cpu.pprof",
            "index":0,"count":64,"data":data});
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(body.to_string()),
                &mock.invocation(),
            )
            .unwrap();
    };
    start(&mut plugin, "/one", 1);
    start(&mut plugin, "/two", 1);
    assert!(mock.view_messages().is_empty());
    start(&mut plugin, "/two", 2);
    let refused = last_response(&mock);
    assert_eq!(refused["token"], 2);
    assert_eq!(refused["background"], "import");
    assert!(refused["error"].as_str().unwrap().contains("still saving"));
    assert_eq!(plugin.uploads.len(), 2);

    let first = ("/one".to_owned(), Some(1));
    let second = ("/two".to_owned(), Some(1));
    plugin.uploads.get_mut(&first).unwrap().updated -= Duration::from_secs(51);
    start(&mut plugin, "/two", 3);
    assert_eq!(mock.view_messages().len(), 1);
    assert!(!plugin.uploads.contains_key(&first));
    assert!(plugin.uploads.contains_key(&second));
    assert_eq!(plugin.uploads.len(), 2);
    plugin
        .handle_request(Request::Purge, &mock.invocation())
        .unwrap();
    assert!(plugin.uploads.is_empty());
}

#[test]
fn closing_a_project_discards_only_its_pending_import() {
    let mock = MockHost::install().with_capabilities(&["storage", "project.read", "events"]);
    mock.set_setting("retainProfiles", "true");
    mock.set_project_root(Some("/p"));
    let mut plugin = Profiler::default();
    plugin
        .activate(&mock.context("norosaroyan.go-profiler"))
        .unwrap();
    assert!(
        mock.subscriptions()
            .contains(&openidea_plugin::EventKind::ProjectClosed)
    );
    let ctx = mock.invocation();
    plugin
        .handle_request(
            Request::Import {
                name: "test.pprof".into(),
                index: 0,
                count: 2,
                data: STANDARD.encode(vec![1; 256 << 10]),
            },
            &ctx,
        )
        .unwrap();
    plugin.handle_events(&[openidea_plugin::Event::ProjectClosed("/p2".into())], &ctx);
    assert_eq!(plugin.uploads.len(), 1);
    plugin.handle_events(&[openidea_plugin::Event::ProjectClosed("/p".into())], &ctx);
    assert!(plugin.uploads.is_empty());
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
    event(Request::Poll(Poll::default())).unwrap();
    assert_eq!(last_response(&mock)["ended"], true);
    assert!(mock.view_badges().is_empty());
    mock.set_project_root(Some("/project"));
    event(Request::Poll(Poll {
        restore: true,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(mock.view_badges()[VIEW], "●");
    let capture = |kind: &str| Request::Snapshot {
        session: None,
        kind: kind.into(),
        known: None,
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
fn shared_project_polls_recover_missed_output_and_stopped_siblings() {
    let mock = MockHost::install().with_capabilities(&["project.read", "process:go"]);
    mock.set_project_root(Some("/p"));
    let ctx = mock.invocation();
    let mut plugin = Profiler::default();
    let mut send = |body: serde_json::Value| {
        plugin
            .handle(VIEW, ViewEvent::Message(body.to_string()), &ctx)
            .unwrap();
        last_response(&mock)
    };
    let first = send(json!({"op":"launch","package":".","args":[]}));
    let second = send(json!({"op":"launch","package":"./other","args":[]}));
    let a = first["live"]["id"].as_str().unwrap();
    let b = second["live"]["id"].as_str().unwrap();
    assert_eq!(send(json!({"op":"stop","session":b}))["ended"], true);

    let before = mock.view_messages().len();
    let recovered = send(json!({"op":"poll","known":{(a):0,(b):0}}));
    let messages = mock.view_messages();
    assert_eq!(messages.len(), before + 2);
    let stopped: serde_json::Value = serde_json::from_str(&messages[before].1).unwrap();
    assert_eq!(stopped, json!({"ended":true,"session":b}));
    assert_eq!(recovered["live"]["id"], a);
    assert_eq!(recovered["live"]["output"], "started: go\n");
    assert_eq!(recovered["live"]["restored"], true);
    let position = recovered["live"]["position"].as_u64().unwrap();
    let next = send(json!({"op":"poll","known":{(a):position}}));
    assert_eq!(next["live"]["output"], "");
    assert_eq!(next["live"]["restored"], false);
    assert_eq!(mock.view_badges()[VIEW], "●");
}

#[test]
fn shared_project_polls_leave_a_ready_dump_for_the_requesting_view() {
    let mock = MockHost::install().with_capabilities(&["project.read", "process:go"]);
    mock.set_project_root(Some("/project"));
    let mut plugin = Profiler::default();
    let mut send = |request: serde_json::Value| {
        let before = mock.view_messages().len();
        plugin
            .handle(
                VIEW,
                ViewEvent::Message(request.to_string()),
                &mock.invocation(),
            )
            .unwrap();
        mock.view_messages()[before..]
            .iter()
            .map(|(_, text)| serde_json::from_str::<serde_json::Value>(text).unwrap())
            .collect::<Vec<_>>()
    };
    let launch = send(json!({"op":"launch","package":".","args":[]}));
    let id = launch[0]["live"]["id"].as_str().unwrap();
    let base = format!("{}/session-{id}", fs::plugin_dir().unwrap());
    let dump = b"goroutine 1 [select]:\nmain.main()\n\tmain.go:2\n";
    let start = send(json!({"op":"snapshot","kind":"goroutinedump","session":id,"token":857}));
    assert_eq!(start[0]["live"]["waiting"], true);
    let path = format!("{base}.snapshot");
    fs::write_bytes(&path, dump).unwrap();
    let state = json!({"PID":42,"Time":10,"Leaks":false,"Version":"go1.26","Rates":{},
        "CPU":1,"Heap":10,"Goroutines":3,"Recording":false,"Sequence":1,"Error":""});
    fs::write_bytes(&format!("{base}.state"), state.to_string().as_bytes()).unwrap();

    for other in [
        json!({"op":"poll","restore":true}),
        json!({"op":"poll","capture":858}),
    ] {
        let batch = send(other);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0]["live"]["waiting"], true);
        assert_eq!(batch[0]["live"]["stats"]["pid"], 42);
        assert!(batch[0].get("token").is_none());
        assert_eq!(fs::read_bytes(&path).unwrap(), dump);
    }
    let batch = send(json!({"op":"poll","capture":857}));
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0]["live"]["waiting"], false);
    assert_eq!(batch[1]["token"], 857);
    assert_eq!(batch[1]["session"], id);
    assert_eq!(batch[1]["dump"].as_str().unwrap().as_bytes(), dump);
    assert!(fs::read_bytes(&path).unwrap().is_empty());
    assert_eq!(send(json!({"op":"poll","capture":857})).len(), 1);
}

#[test]
fn abandoned_captures_expire_without_forwarding_or_retaining_the_bytes() {
    let mock = MockHost::install().with_capabilities(&["project.read", "process:go", "storage"]);
    mock.set_project_root(Some("/p"));
    mock.set_setting("retainProfiles", "true");
    mock.set_setting("agentAccess", "true");
    let ctx = mock.invocation();
    let mut plugin = Profiler::default();
    let project = ctx.project().unwrap();
    let config = config::resolve(&project, ".", None, vec![], true).unwrap();
    let id = plugin.start(&project, config, false).unwrap();
    let base = format!("{}/session-{id}", fs::plugin_dir().unwrap());
    let path = format!("{base}.snapshot");
    for sequence in 1..=2 {
        let run = plugin.sessions.get_mut(&id).unwrap();
        run.capture("heap", Some(857)).unwrap();
        run.capture_token = Some((857, Instant::now()));
        fs::write_bytes(&path, b"abandoned capture").unwrap();
        let state = json!({"PID":42,"Time":sequence,"Leaks":false,"Version":"go1.26","Rates":{},
            "CPU":1,"Heap":10,"Goroutines":3,"Recording":false,"Sequence":sequence,"Error":""});
        fs::write_bytes(&format!("{base}.state"), state.to_string().as_bytes()).unwrap();
        let count = mock.view_messages().len();
        if sequence == 1 {
            plugin.poll("/p", None, Poll::default()).unwrap();
        } else {
            use openidea_plugin::McpProvider;
            let runs = plugin.call("list_profiled_runs", "{}", &ctx).unwrap();
            assert!(!runs.contains("abandoned capture"));
        }
        assert!(plugin.sessions[&id].waiting.is_none());
        assert!(plugin.sessions[&id].capture_token.is_none());
        assert_eq!(mock.view_messages().len(), count + 1);
        assert_eq!(last_response(&mock)["live"]["waiting"], false);
        assert!(last_response(&mock).get("token").is_none());
        assert!(fs::read_bytes(&path).unwrap().is_empty());
        assert!(history::list("/p").unwrap().is_empty());
    }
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
fn stack_navigation_checks_saved_project_line_and_enclosing_function() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("go.mod", "module example.org/app");
    let src = "package pkg\nfunc (p *Pool[T]) wait() {\n\t<-p.done\n}\nfunc other() {}\n";
    mock.add_file("pkg/pool.go", src);
    mock.add_file("main.go", "package main\nfunc main() { select {} }\n");
    let jump = |path: &str, line: u32, symbol: &str| {
        send(
            &mock,
            json!({"op":"source","path":path,"line":line,"symbol":symbol}),
        );
    };
    let symbol = "example.org/app/pkg.(*Pool[...]).wait.func1";
    jump("example.org/app/pkg/pool.go", 3, symbol);
    jump("/project/main.go", 2, "main.main");
    assert_eq!(
        mock.opened_locations(),
        [
            ("/project/pkg/pool.go".into(), 2, 0),
            ("/project/main.go".into(), 1, 0),
        ]
    );
    for (path, line, name) in [
        ("pkg/pool.go", 0, symbol),
        ("pkg/pool.go", 99, symbol),
        ("pkg/pool.go", 5, symbol),
        ("pkg/pool.go", 3, "other.org/app/pkg.(*Pool).wait"),
        ("pkg/pool.go", 3, "example.org/app/pkg.(*Other).wait"),
        ("pkg/pool.go", 3, "example.org/app/pkg.(*Pool).waiting"),
        ("/elsewhere/pkg/pool.go", 3, symbol),
        ("../pkg/pool.go", 3, symbol),
    ] {
        jump(path, line, name);
        assert!(last_response(&mock)["error"].is_string());
    }
    mock.add_file_bytes("pkg/pool.go", src.as_bytes());
    mock.add_file("pkg/pool.go", &format!("\n{src}"));
    jump("pkg/pool.go", 3, symbol);
    assert!(last_response(&mock)["error"].is_string());
    assert_eq!(mock.opened_locations().len(), 2);
}

#[test]
fn frames_require_a_real_declaration_even_when_text_in_comments_and_literals_matches() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("go.mod", "module example.org/service\n");
    mock.add_file(
        "worker.go",
        r#"package worker
/*
func fake() {
    wait()
}
*/
const source = `
func fake() {
    wait()
}`
func done() {} // already finished
var work = 1
func real() {
    println("}")
}
"#,
    );
    for (line, symbol) in [
        (4, "worker.fake"),
        (9, "worker.fake"),
        (12, "worker.done"),
        (14, "worker.real.other"),
        (14, "worker.real.func"),
        (14, "worker.real.func4.invalid"),
        (14, "worker.real.77"),
        (14, "worker.real[...].fake[...]"),
        (14, "worker.rea[...]l"),
        (14, "worker.real.func1\x01"),
        (14, "other.org/service.real"),
    ] {
        send(
            &mock,
            json!({"op":"source","path":"worker.go","line":line,"symbol":symbol}),
        );
        assert!(last_response(&mock)["error"].is_string(), "{line} {symbol}");
        assert!(mock.opened_locations().is_empty(), "{line} {symbol}");
    }
    send(
        &mock,
        json!({"op":"source","path":"worker.go","line":14,"symbol":"worker.real"}),
    );
    assert_eq!(
        mock.opened_locations(),
        [("/project/worker.go".into(), 13, 0)]
    );
}

#[test]
fn trimmed_frames_resolve_nested_modules_test_packages_and_compiler_symbols() {
    let mock = MockHost::install().with_capabilities(&["project.read"]);
    mock.set_project_root(Some("/project"));
    mock.add_file("go.mod", "module example.org/outer");
    mock.add_file("services/books/go.mod", "module `example.org/books.v2`\n");
    let source = "package books\nimport (\"context\")\ntype Pool[T any] struct{}\nfunc (\n    p *Pool[T]) Serve(ctx context.Context) {\n    <-ctx.Done()\n}\n";
    mock.add_file("services/books/pool.go", source);
    mock.add_file(
        "services/books/pool_test.go",
        "package books_test\nfunc TestServe() { select {} }\n",
    );
    mock.add_file(
        "services/books/q.go",
        "package books\nfunc Get[T any]() {\n\tselect {}\n}\n",
    );
    for (file, line, symbol) in [
        ("pool.go", 6, "example.org/books%2ev2.(*Pool[...]).Serve"),
        ("pool.go", 6, "books.(*Pool[go.shape.int]).Serve.func1.2"),
        (
            "pool_test.go",
            2,
            "example.org/books%2ev2_test.TestServe.func1",
        ),
        ("q.go", 3, "example.org/books.v2.Get[...].gowrap1"),
    ] {
        let before = mock.opened_locations().len();
        send(
            &mock,
            json!({"op":"source","path":format!("example.org/books.v2/{file}"),"line":line,"symbol":symbol}),
        );
        assert_eq!(
            mock.opened_locations().len(),
            before + 1,
            "{symbol} {:?}",
            mock.view_messages().last()
        );
        assert_eq!(
            mock.opened_locations().last(),
            Some(&(format!("/project/services/books/{file}"), line - 1, 0))
        );
    }
    for (file, symbol) in [
        (
            "example.org/outer/services/books/pool.go",
            "books.(*Pool[...]).Serve",
        ),
        (
            "example.org/books.v2/pool.go",
            "example.org/books%2ev2_test.(*Pool).Serve",
        ),
        (
            "example.org/books.v2/pool.go",
            "example.org/books%2ev2.(*Other).Serve",
        ),
    ] {
        send(
            &mock,
            json!({"op":"source","path":file,"line":6,"symbol":symbol}),
        );
        assert!(last_response(&mock)["error"].is_string());
    }
    assert_eq!(mock.opened_locations().len(), 4);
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
