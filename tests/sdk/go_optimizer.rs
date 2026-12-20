#[test]
fn go_profiler_release_test() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde_json::json;
    use std::io::{Read, Write};
    let f = fixture(Limits::default());
    let repo = PathBuf::from(std::env::var("GO_PROFILER_ROOT").unwrap());
    std::fs::create_dir_all(f.project.join("cmd/sample")).unwrap();
    for file in [
        "go.mod",
        "workload_test.go",
        "record.go",
        "escapes.go",
        "cmd/sample/main.go",
    ] {
        std::fs::copy(repo.join("tests/workload").join(file), f.project.join(file)).unwrap();
    }
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&f.project)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "record.go", "escapes.go", "go.mod"]);
    git(&["commit", "-qm", "fixture"]);
    let id = "norosaroyan.go-profiler";
    let archive = PathBuf::from(std::env::var("GO_PROFILER_ARCHIVE").unwrap());
    let index = std::env::var("GO_PROFILER_MARKET_INDEX").ok();
    let path = if let Some(url) = &index {
        f.host.set_market_url(Some(url.clone()));
        let listing = f.host.refresh_market().unwrap();
        assert!(
            listing
                .iter()
                .any(|item| item.entry.id == id && item.compatible)
        );
        f.host.download_market_plugin(id).unwrap()
    } else {
        f.host.unpack_package(&archive).unwrap()
    };
    let preview = f.host.preview_install(&path).unwrap();
    assert!(preview.needs_consent && preview.id == id);
    assert_eq!(preview.unsigned, index.is_none());
    if index.is_some() {
        assert_eq!(preview.publisher.as_deref(), Some("norosaroyan"));
        println!("Passed marketplace download and trusted publisher verification.");
    }
    assert!(preview.description.contains("Start CPU Recording"));
    let info = f.install(&path);
    f.host.release_package_preview(&path);
    assert_eq!(
        info.change_notes
            .as_deref()
            .unwrap()
            .lines()
            .next()
            .unwrap(),
        format!("## {}", info.version)
    );
    for file in [
        "docs/overview.md",
        "CHANGELOG.md",
        "README.md",
        "profiler-running.svg",
        "settings.schema.json",
        "skills/go-profiler/SKILL.md",
        "web/graph.js",
        "web/leaks.js",
        "web/analysis.js",
        "web/report.js",
        "web/launcher.js",
        "web/app.js",
        "web/style.css",
        "web/index.html",
        "web/session.js",
        "dist/plugin.wasm",
    ] {
        assert_eq!(
            std::fs::read(f.installed(id).join(file)).unwrap(),
            std::fs::read(repo.join(file)).unwrap(),
            "{file}"
        );
    }
    assert!(info.error.is_none(), "{:?}", info.error);
    f.run(id, "leaks", None).unwrap();
    assert!(f.take_events().into_iter().any(|(_, event)| matches!(event,
        PluginEvent::ViewMessage{message,..} if serde_json::from_str::<serde_json::Value>(&message).unwrap()==json!({"tool":"leaks"})
    )));
    f.run(id, "show", None).unwrap();
    let send = |v: serde_json::Value| {
        f.host
            .view_event(
                id,
                "profiler",
                ide_plugin::ViewEvent::Message {
                    text: v.to_string(),
                },
                f.inv(),
            )
            .unwrap();
        f.take_events()
            .into_iter()
            .map(|(_, e)| e)
            .collect::<Vec<_>>()
    };
    let profile = |events: Vec<PluginEvent>| {
        let body = events
            .into_iter()
            .find_map(|e| match e {
                PluginEvent::ViewMessage { message, .. } => Some(message),
                _ => None,
            })
            .expect("no web response");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            v["data"].as_str().is_some_and(|s| s.starts_with("H4sI")),
            "{:?}",
            v["error"]
        );
        println!("{}: {} chars", v["name"], v["data"].as_str().unwrap().len());
    };
    profile(send(
        json!({"op":"test","kind":"cpu","package":".","benchmark":true,"filter":"BenchmarkEncode"}),
    ));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        let n = socket.read(&mut buf).unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("GET /debug/pprof/heap "));
        let bytes = std::fs::read(std::env::var("GO_HEAP_FILE").unwrap()).unwrap();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )
        .unwrap();
        socket.write_all(&bytes).unwrap();
    });
    profile(send(
        json!({"op":"service","kind":"heap","port":port,"seconds":10}),
    ));
    service.join().unwrap();
    let events =
        send(json!({"op":"source","path":"example.org/workload/workload_test.go","line":11}));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PluginEvent::OpenLocation { line: 10, .. })),
        "{events:?}"
    );
    for (symbol, matches) in [
        ("example.org/workload.BenchmarkEncode", true),
        ("main.other", false),
    ] {
        let events = send(
            json!({"op":"source","path":"example.org/workload/workload_test.go",
            "line":14,"symbol":symbol}),
        );
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e, PluginEvent::OpenLocation { line: 13, .. })),
            matches,
            "{events:?}"
        );
    }
    let nested = f.project.join("workers");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(nested.join("go.mod"), "module example.org/jobs.v2\n").unwrap();
    let worker = nested.join("worker.go");
    let source = "package jobs\nimport (\"context\")\n// 📚\ntype Pool[T any] struct{}\nfunc (p *Pool[T]) Wait(ctx context.Context) {\n  <-ctx.Done()\n}\n";
    std::fs::write(&worker, source).unwrap();
    let navigate = || {
        send(json!({"op":"source","path":"example.org/jobs.v2/worker.go",
            "line":6,"symbol":"example.org/jobs%2ev2.(*Pool[...]).Wait"}))
    };
    let opened = |events: &[PluginEvent]| {
        events
            .iter()
            .any(|e| matches!(e, PluginEvent::OpenLocation { line: 5, .. }))
    };
    let event = navigate();
    assert!(opened(&event), "{event:?}");
    std::fs::write(&worker, source.replace("Wait(", "Done(")).unwrap();
    assert!(!opened(&navigate()));
    std::fs::write(
        &worker,
        format!(
            "package jobs\n/*\n{}*/\n",
            &source[source.find("//").unwrap()..]
        ),
    )
    .unwrap();
    assert!(!opened(&navigate()));
    std::fs::write(&worker, source).unwrap();
    let other = f.project.join("workers-copy");
    std::fs::create_dir(&other).unwrap();
    std::fs::copy(nested.join("go.mod"), other.join("go.mod")).unwrap();
    std::fs::copy(&worker, other.join("worker.go")).unwrap();
    assert!(!opened(&navigate()));
    std::fs::remove_dir_all(&other).unwrap();
    std::fs::remove_dir_all(&nested).unwrap();
    println!(
        "Passed trimmed generic stack navigation, changed declaration, comment and duplicate module checks."
    );
    let messages = |input| {
        send(input)
            .into_iter()
            .filter_map(|e| match e {
                PluginEvent::ViewMessage { message, .. } => {
                    Some(serde_json::from_str::<serde_json::Value>(&message).unwrap())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for (file, mode, filter) in [
        ("cmd/sample/main.go", "app", "^main$"),
        ("workload_test.go", "benchmark", "^BenchmarkEncode$"),
    ] {
        let path = f.project.join(file);
        let doc = ide_plugin::ProviderDocument {
            path: path.clone(),
            language: "go".into(),
            version: 1,
            text: std::fs::read_to_string(path).unwrap(),
        };
        let (actions, late) = f.host.language_gutter_actions(&doc, Some(&f.project));
        assert_eq!(actions.len(), 1, "{actions:?} {late:?}");
        let (owner, action) = &actions[0];
        assert_eq!(owner, id);
        assert_eq!(action.command, "profile");
        f.run(id, &action.command, action.argument.as_deref())
            .unwrap();
        let selection = f
            .take_events()
            .into_iter()
            .find_map(|(_, event)| match event {
                PluginEvent::ViewMessage { message, .. } => {
                    Some(serde_json::from_str::<serde_json::Value>(&message).unwrap())
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(selection["mode"], mode);
        assert_eq!(selection["filter"], filter);
    }
    let annotated = messages(
        json!({"op":"annotate","items":[{"path":"example.org/workload/record.go","line":10,"label":"1.0 ms","detail":"sample cost"}]}),
    );
    assert_eq!(annotated[0]["annotated"], 1, "{annotated:?}");
    let mcp = |tool: &str, args: serde_json::Value| {
        f.host.call_mcp_tool(
            id,
            tool,
            &args.to_string(),
            f.inv(),
            &ide_core::CancellationToken::new(),
        )
    };
    assert_eq!(
        f.host
            .mcp_tools(&f.project)
            .iter()
            .filter(|(p, _, _)| p == id)
            .count(),
        12
    );
    assert!(mcp("list_profiles", json!({})).is_err());
    let agent = |tool: &str, args: serde_json::Value| -> serde_json::Value {
        let response = mcp(tool, args).unwrap_or_else(|e| panic!("{tool}: {e:?}"));
        serde_json::from_str(&response).unwrap()
    };
    for kind in ["escape", "layout"] {
        let output = messages(json!({"op":"analyze","package":".","kind":kind}));
        assert_eq!(output[0]["analysis"], kind, "{output:?}");
        if kind == "escape" {
            assert!(
                output[0]["result"]
                    .as_str()
                    .unwrap()
                    .contains("escapes to heap")
            );
        } else {
            let row = &output[0]["result"]["rows"][0];
            assert_eq!(row["Proposed"], 16);
            assert_eq!(row["Editable"], true);
            assert!(row.get("Edit").is_none());
        }
    }
    std::fs::create_dir_all(f.project.join(".openidea")).unwrap();
    std::fs::create_dir_all(f.project.join("other/cmd/second")).unwrap();
    std::fs::write(
        f.project.join("other/go.mod"),
        "module other.example/test\n\ngo 1.24\n",
    )
    .unwrap();
    std::fs::write(
        f.project.join(".env"),
        "export PROFILER_SVC='value from dotenv'\nPROFILER_MODE=auto\n",
    )
    .unwrap();
    std::fs::write(f.project.join("extra.env"), "PROFILER_EXTRA=custom\n").unwrap();
    std::fs::create_dir_all(f.project.join(".run")).unwrap();
    std::fs::write(f.project.join(".run/sample.run.xml"), r#"
        <component name="ProjectRunConfigurationManager">
          <configuration name="Sample app" type="GoApplicationRunConfiguration" factoryName="Go Application">
            <working_directory value="$PROJECT_DIR$" />
            <kind value="PACKAGE" />
            <package value="example.org/workload/cmd/sample" />
            <parameters value="--sample &quot;saved args&quot;" />
            <envs><env name="PROFILER_MODE" value="development" /></envs>
          </configuration>
        </component>"#).unwrap();
    let imported =
        ide_run::import_configs(&f.project, ide_run::import::RunImportSource::Jetbrains, &[])
            .unwrap();
    assert_eq!(imported.imported.len(), 1);
    let mut config = imported.imported.into_iter().next().unwrap().config;
    config.extras.env_files.push("extra.env".into());
    config.extras.local = true;
    ide_run::save_user_configs(&f.project, &[config]).unwrap();
    let main_file = f.project.join("cmd/sample/main.go");
    let sample = std::fs::read_to_string(&main_file)
        .unwrap()
        .replace("\"fmt\"", "\"fmt\"\n\"os\"");
    std::fs::write(&main_file, sample.replace("func main() {", r#"
        func init() {
            if os.Getenv("PROFILER_SVC") != "value from dotenv" || os.Getenv("PROFILER_MODE") != "development" ||
               os.Getenv("PROFILER_EXTRA") != "custom" || os.Getenv("PROFILER_PARENT") != "inherited" ||
               os.Args[1] != "--sample" || os.Args[2] != "saved args" || os.Args[3] != "more" {
                panic("bad application environment or arguments")
            }
        }
        func main() {"#)).unwrap();
    std::fs::write(
        f.project.join("other/cmd/second/main.go"),
        sample.replace(
            "func main() {",
            r#"
        func init() {
            if os.Getenv("PROFILER_MODE") != "auto" { panic("missing project .env") }
        }
        func main() {"#,
        ),
    )
    .unwrap();
    let nested = f.project.join("other/cmd/second/types.go");
    std::fs::write(
        &nested,
        "package main\ntype Nested struct {\n A byte\n B int64\n C byte\n}\n",
    )
    .unwrap();
    let test_dir = f.project.join("other");
    std::fs::write(
        test_dir.join("sample_test.go"),
        "package other\nimport \"testing\"\nfunc TestOnly(t *testing.T) {}\n",
    )
    .unwrap();
    let test = |filter: &str| {
        messages(
            json!({"op":"test","kind":"heap","package":"./other","filter":filter,"benchmark":false}),
        )
    };
    let invalid = messages(
        json!({"op":"test","kind":"wrong","benchmark":false,"package":".","filter":"","token":348}),
    );
    assert!(invalid[0]["error"].is_string());
    assert_eq!(invalid[0]["token"], 348);
    let none = test("^TestMissing$");
    assert!(
        none[0]["error"]
            .as_str()
            .is_some_and(|s| s.contains("No tests")),
        "{none:?}"
    );
    let hit = test("^TestOnly$");
    assert!(hit[0]["data"].is_string(), "{hit:?}");
    let multi = messages(
        json!({"op":"test","kind":"cpu","also":["heap","mutex","block"],"package":"./other","filter":"^TestOnly$","benchmark":false}),
    );
    assert_eq!(multi.len(), 4, "{multi:?}");
    assert_eq!(multi[0]["workload"]["count"], 4);
    assert!(
        multi[0]["workload"]["output"]
            .as_str()
            .unwrap()
            .contains("TestOnly")
    );
    assert!(
        multi
            .iter()
            .all(|m| m["data"].as_str().is_some_and(|s| s.starts_with("H4sI")))
    );
    let choices = messages(json!({"op":"discover"}));
    println!("choices: {choices:?}");
    let configs = choices[0]["configurations"].as_array().unwrap();
    assert_eq!(configs.len(), 3);
    assert!(!choices[0].to_string().contains("development"));
    assert_eq!(configs[0]["label"], "Sample app");
    assert_eq!(configs[0]["runId"], "user:sample-app");
    let context = json!({"configId":configs[0]["runId"],"id":"run-2","kind":"go","running":true,"debug":false});
    f.run(id, "from-console", Some(&context.to_string()))
        .unwrap();
    assert!(f.take_events().into_iter().any(|(_, event)| matches!(event,
        PluginEvent::ViewMessage{message,..} if serde_json::from_str::<serde_json::Value>(&message).unwrap()["consoleConfig"]=="user:sample-app"
    )));
    assert_eq!(configs[0]["package"], "./cmd/sample");
    assert_eq!(configs[1]["package"], "./cmd/sample");
    assert_eq!(configs[2]["package"], "./other/cmd/second");
    std::fs::write(
        f.project.join("extra.env"),
        "PROFILER_PARENT=blocked-value\n",
    )
    .unwrap();
    let conflict = messages(
        json!({"op":"launch","package":configs[0]["package"],"config":configs[0]["config"],"args":[]}),
    );
    assert!(
        conflict[0]["error"]
            .as_str()
            .unwrap()
            .contains("Remove the duplicate"),
        "{conflict:?}"
    );
    assert!(!conflict[0].to_string().contains("blocked-value"));
    std::fs::write(f.project.join("extra.env"), "PROFILER_EXTRA=custom\n").unwrap();
    let badge = || {
        f.host
            .view_badges_snapshot("main")
            .into_iter()
            .find(|b| b.plugin_id == id && b.view == "profiler")
            .map(|b| b.badge)
    };
    let toolbar_running = || {
        f.host
            .context_keys(Some("main"))
            .iter()
            .any(|c| c.plugin_id == id && c.key == "running" && c.value == "true")
    };
    assert_eq!(badge(), None);
    assert!(!toolbar_running());
    let started = messages(
        json!({"op":"launch","package":configs[0]["package"],"config":configs[0]["config"],"args":["more"]}),
    );
    assert!(started[0]["live"].is_object(), "{started:?}");
    assert_eq!(started[0]["live"]["variables"], 3);
    assert_eq!(badge().as_deref(), Some("●"));
    assert!(toolbar_running());
    assert!(f.host.view_badges_snapshot("other").is_empty());
    f.workspace.settings.lock().insert(
        id.into(),
        serde_json::from_value(json!({"agentAccess":true,"retainProfiles":true})).unwrap(),
    );
    assert_eq!(
        agent("list_profiled_runs", json!({}))["runs"][0]["session"],
        started[0]["live"]["id"]
    );
    let denied = mcp(
        "stop_profiled_run",
        json!({"session":started[0]["live"]["id"]}),
    )
    .unwrap_err();
    assert!(denied.to_string().contains("agent-launched"), "{denied}");
    f.take_events();
    let wait = |want: &str| {
        let start = Instant::now();
        loop {
            let batch = messages(json!({"op":"poll","capture":810}));
            for msg in &batch {
                assert!(
                    msg["error"].is_null() && msg["live"]["exit"].is_null(),
                    "{batch:?}"
                );
                if want == "start" && msg["live"]["stats"]["pid"].is_u64() {
                    return;
                }
                if want == "record" && msg["live"]["stats"]["recording"] == true {
                    return;
                }
                if msg["name"].as_str().is_some_and(|s| s.starts_with(want)) {
                    assert_eq!(msg["token"], 810);
                    assert!(msg["data"].as_str().unwrap().starts_with("H4sI"));
                    println!("received {}", msg["name"]);
                    return;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(30), "{batch:?}");
            std::thread::sleep(Duration::from_millis(150));
        }
    };
    wait("start");
    for (action, want) in [
        ("record", "record"),
        ("heapgc", "app-heapgc"),
        ("finish", "app-cpu"),
        ("goroutine", "app-goroutine"),
    ] {
        let result = messages(json!({"op":"snapshot","kind":action,"token":810}));
        assert!(result[0]["live"].is_object(), "{result:?}");
        wait(want);
        assert_eq!(
            badge().as_deref(),
            Some(if matches!(action, "record" | "heapgc") {
                "REC"
            } else {
                "●"
            })
        );
        if action == "heapgc" {
            let restored = messages(json!({"op":"poll","restore":true}));
            assert_eq!(restored[0]["live"]["restored"], true);
            assert!(
                restored[0]["live"]["stats"]["recordingMs"]
                    .as_u64()
                    .unwrap()
                    > 0
            );
            assert!(
                restored[0]["live"]["output"]
                    .as_str()
                    .unwrap()
                    .contains("Sample running")
            );
            assert_eq!(messages(json!({"op":"poll"}))[0]["live"]["output"], "");
        }
    }
    let first_id = &started[0]["live"]["id"];
    let history = messages(json!({"op":"history"}));
    let mut batch =
        messages(json!({"op":"snapshot","kind":"goroutinedump","session":first_id,"token":811}));
    let timer = Instant::now();
    loop {
        assert!(
            batch
                .iter()
                .all(|m| m["error"].is_null() && m["data"].is_null() && m["entry"].is_null())
        );
        if let Some(message) = batch.iter().find(|m| m["dump"].is_string()) {
            assert_eq!(message["session"], *first_id);
            assert_eq!(message["token"], 811);
            let dump = message["dump"].as_str().unwrap();
            assert!(dump.starts_with("goroutine ") && dump.contains("main.main("));
            break;
        }
        assert!(timer.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(120));
        let status = agent("list_profiled_runs", json!({}));
        assert_eq!(status["runs"][0]["pending"], "goroutinedump");
        assert!(!status.to_string().contains("main.main("));
        f.take_events();
        let observer = messages(json!({"op":"poll"}));
        assert_eq!(observer.len(), 1);
        assert_eq!(observer[0]["live"]["waiting"], true);
        assert!(observer[0].get("token").is_none());
        batch = messages(json!({"op":"poll","capture":811}));
    }
    assert!(messages(json!({"op":"poll"}))[0].get("token").is_none());
    assert_eq!(messages(json!({"op":"history"})), history);
    println!("Passed live dump routing across observer and MCP polls with unchanged history.");
    let second = messages(json!({"op":"launch","package":configs[2]["package"],"args":[]}));
    assert!(second[0]["live"].is_object(), "{second:?}");
    let second_id = &second[0]["live"]["id"];
    assert_ne!(first_id, second_id);
    assert!(messages(json!({"op":"stop"}))[0]["error"].is_string());
    let start = Instant::now();
    loop {
        let batch = messages(json!({"op":"poll"}));
        assert_eq!(batch.len(), 2, "{batch:?}");
        if batch.iter().all(|m| m["live"]["stats"]["pid"].is_u64()) {
            assert_ne!(
                batch[0]["live"]["stats"]["pid"],
                batch[1]["live"]["stats"]["pid"]
            );
            assert_eq!(batch[1]["live"]["stats"]["rates"]["Block"], 10000);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(150));
    }
    assert_eq!(
        messages(json!({"op":"stop","session":first_id}))[0]["ended"],
        true
    );
    assert_eq!(messages(json!({"op":"poll"}))[0]["live"]["id"], *second_id);
    assert_eq!(badge().as_deref(), Some("●"));
    assert!(toolbar_running());
    assert_eq!(
        messages(json!({"op":"snapshot","kind":"heap","session":second_id,"token":810}))[0]["live"]
            ["id"],
        *second_id
    );
    wait("app-heap");
    assert_eq!(
        messages(json!({"op":"stop","session":second_id}))[0]["ended"],
        true
    );
    assert_eq!(
        std::fs::read_dir(f.project.join("cmd/sample"))
            .unwrap()
            .count(),
        1
    );

    assert_eq!(badge(), None);
    assert!(!toolbar_running());
    println!(
        "Passed per-window dock dot and toolbar context, REC, reattach, output replay and last-session cleanup."
    );
    let one = messages(
        json!({"op":"analyze","kind":"escape","scope":"file","file":"escapes.go","env":"PROFILER_FOO=A;PROFILER_BAR=B"}),
    );
    let log = one[0]["result"]
        .as_str()
        .unwrap_or_else(|| panic!("{one:?}"));
    assert!(
        log.contains("flow:") && log.contains("moved to heap: x") && !log.contains("record.go:")
    );
    assert_eq!(one[0]["functions"]["escapes.go"][0]["Name"], "Keep");
    assert!(
        one[0]["events"].as_array().is_some_and(
            |events| !events.is_empty() && events.iter().all(|e| e["File"] == "escapes.go")
        ),
        "{one:?}"
    );
    let revision = &one[0]["revisions"]["escapes.go"];
    assert!(revision.is_u64());
    let function = &one[0]["functions"]["escapes.go"][1];
    let annotations = json!({"op":"annotate","items":[{
        "path":"escapes.go","line":6,"label":"1 decision","detail":"moved to heap: x\nflow: x",
        "revision":revision,"declaration":{"name":function["Name"],"line":function["NameLine"],"column":function["NameColumn"]}
    }]});
    assert_eq!(messages(annotations.clone())[0]["functions"], 1);
    let path = f.project.join("escapes.go");
    let mut go_doc = ide_plugin::ProviderDocument {
        path: path.clone(),
        language: "go".into(),
        version: 1,
        text: std::fs::read_to_string(&path).unwrap(),
    };
    let hover =
        |doc: &ide_plugin::ProviderDocument| f.host.provide_hover(doc, ide_core::Pos::new(5, 6));
    assert!(eventually(|| hover(&go_doc)
        .iter()
        .any(
            |h| h.markdown.contains("moved to heap: x") && h.markdown.contains("flow: x")
        )));
    assert!(
        f.host
            .provide_hover(&go_doc, ide_core::Pos::new(5, 0))
            .is_empty()
    );
    go_doc.text.push_str("// changed\n");
    assert!(hover(&go_doc).is_empty());
    std::fs::write(&path, &go_doc.text).unwrap();
    let stale = messages(annotations.clone());
    assert_eq!(stale[0]["annotated"], 0);
    assert_eq!(stale[0]["skipped"], 1);
    let nav = messages(
        json!({"op":"source","path":"escapes.go","line":6,"column":6,"revision":revision}),
    );
    assert!(nav[0]["error"].as_str().unwrap().contains("source changed"));
    std::fs::copy(repo.join("tests/workload/escapes.go"), &path).unwrap();
    go_doc.text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(messages(annotations.clone())[0]["functions"], 1);
    assert!(messages(json!({"op":"clear"})).is_empty());
    assert!(hover(&go_doc).is_empty());
    println!(
        "Passed native function hover, changed-buffer refusal, stale navigation refusal and clearing."
    );
    let nested_run = messages(
        json!({"op":"analyze","kind":"escape","scope":"file","file":"other/cmd/second/main.go"}),
    );
    assert!(
        nested_run[0]["result"]
            .as_str()
            .is_some_and(|s| s.contains("other/cmd/second/main.go:")),
        "{nested_run:?}"
    );
    let all = messages(json!({"op":"analyze","kind":"layout","scope":"project"}));
    let rows = all[0]["result"]["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("{all:?}"));
    assert!(
        rows.iter().any(|r| r["Name"] == "localRecord")
            && rows.iter().any(|r| r["Name"] == "Nested"),
        "{all:?}"
    );
    let changed = messages(json!({"op":"analyze","kind":"layout","scope":"changed"}));
    assert!(
        changed[0]["error"]
            .as_str()
            .is_some_and(|s| s.contains("No changed")),
        "{changed:?}"
    );
    git(&["add", "other/cmd/second/types.go"]);
    let staged = messages(json!({"op":"analyze","kind":"layout","scope":"changed"}));
    assert_eq!(
        staged[0]["result"]["rows"][0]["Name"], "Nested",
        "{staged:?}"
    );
    assert_eq!(staged[0]["result"]["rows"].as_array().unwrap().len(), 1);
    let file = messages(json!({"op":"analyze","kind":"layout","scope":"file","file":"record.go"}));
    assert_eq!(file[0]["result"]["rows"].as_array().unwrap().len(), 1);
    let expired = messages(json!({"op":"apply","report":all[0]["report"],"rows":[0]}));
    assert!(expired[0]["error"].as_str().unwrap().contains("expired"));
    let confirm_during = |request: serde_json::Value, approve: bool, change: &dyn Fn()| {
        std::thread::scope(|scope| {
            println!("checking confirmation {}", request["op"]);
            let running = scope.spawn(|| messages(request));
            let (prompt_id, prompt) = prompt_in_window(&f, "main");
            assert!(matches!(prompt, ide_plugin::Prompt::Confirm { .. }));
            change();
            assert!(f.host.answer_prompt(&prompt_id, approve.then(Vec::new)));
            running.join().unwrap()
        })
    };
    let confirm = |request, approve| confirm_during(request, approve, &|| {});
    let settings = confirm(json!({"op":"inspect","enabled":true,"threshold":4}), true);
    assert_eq!(settings[0]["inspection"]["enabled"], true);
    let record = f.project.join("record.go");
    let saved = || {
        f.host.post_events(
            Some("main"),
            vec![WorkbenchEvent::FileSaved(to_ipc(&record))],
        );
        f.host
            .flush_events_at(Instant::now() + Duration::from_secs(3));
        assert!(f.host.wait_events(Duration::from_secs(20)));
    };
    saved();
    assert!(
        f.workspace
            .diagnostics
            .lock()
            .values()
            .flatten()
            .any(|d| d.code.as_deref() == Some("GoStructLayout")),
        "no on-save warning"
    );
    let mut doc = ide_plugin::ProviderDocument {
        path: record.clone(),
        language: "go".into(),
        version: 1,
        text: std::fs::read_to_string(&record).unwrap(),
    };
    let cursor = ide_core::Pos::new(2, 5);
    let range = ide_core::Range::new(cursor, cursor);
    let mut actions = f.host.provide_code_actions(&doc, range);
    assert_eq!(actions.len(), 1, "{actions:?}");
    let (plugin, action) = actions.pop().unwrap();
    assert!(action.edits.is_empty() && action.title.contains("Record"));
    std::thread::scope(|scope| {
        let running = scope.spawn(|| f.host.resolve_code_action(&plugin, &doc, action, f.inv()));
        let (prompt_id, prompt) = prompt_in_window(&f, "main");
        assert!(matches!(prompt, ide_plugin::Prompt::Confirm { .. }));
        assert!(f.host.answer_prompt(&prompt_id, Some(vec![])));
        let resolved = running.join().unwrap().unwrap();
        assert!(
            f.workspace
                .diagnostics
                .lock()
                .values()
                .flatten()
                .all(|d| d.code.as_deref() != Some("GoStructLayout")),
            "confirmed layout warning survived without a separate save event"
        );
        assert_eq!(
            resolved.edits[0].1[0].new_text,
            "\tCounter int64\n\tFlag    byte\n\tStatus  byte\n"
        );
        check_layout_undo(&record, &doc.text, resolved.edits);
    });
    doc.text.push_str("// unsaved change");
    assert!(f.host.provide_code_actions(&doc, range).is_empty());
    let highlighted =
        send(json!({"op":"source","path":"record.go","line":10,"column":9,"hint":"Go escape"}));
    assert!(
        highlighted.iter().any(|e| matches!(
            e,
            PluginEvent::OpenLocation {
                line: 9,
                column: 8,
                ..
            }
        )),
        "{highlighted:?}"
    );
    assert!(messages(json!({"op":"clear"})).is_empty());
    let invalidated = messages(json!({"op":"apply","report":file[0]["report"],"rows":[0]}));
    assert!(invalidated[0]["error"].is_string(), "{invalidated:?}");
    let fresh = messages(json!({"op":"analyze","kind":"layout","scope":"file","file":"record.go"}));
    let batch = json!({"op":"apply","report":fresh[0]["report"],"rows":[0]});
    let sibling = f.project.join("new_usage.go");
    std::fs::write(
        &sibling,
        "package workload\nvar unexpected = localRecord{1,2,3}\n",
    )
    .unwrap();
    let invalidated = confirm(batch.clone(), true);
    assert!(
        invalidated[0]["error"]
            .as_str()
            .is_some_and(|s| s.contains("package changed")),
        "{invalidated:?}"
    );
    doc.text = std::fs::read_to_string(&record).unwrap();
    let (_, stale_action) = f.host.provide_code_actions(&doc, range).pop().unwrap();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            f.host
                .resolve_code_action(&plugin, &doc, stale_action, f.inv())
        });
        let (pid, _) = prompt_in_window(&f, "main");
        assert!(f.host.answer_prompt(&pid, Some(vec![])));
        assert!(running.join().unwrap().is_err());
    });
    std::fs::remove_file(&sibling).unwrap();

    // Change the editor buffer after Apply has already shown its diff.
    // The disk digest remains valid, so only a new buffer check can catch it.
    f.workspace.open("escapes.go", &[]);
    let buffers = &f.workspace.documents;
    let sibling_id = buffers.by_path(&f.project.join("escapes.go")).unwrap();
    let edit_sibling = |end_line, text: &str| {
        buffers
            .apply_edits(
                sibling_id,
                &[ide_core::TextEdit {
                    range: ide_core::Range::new(
                        ide_core::Pos::new(1, 0),
                        ide_core::Pos::new(end_line, 0),
                    ),
                    new_text: text.into(),
                }],
            )
            .unwrap();
    };
    let refused = confirm_during(batch.clone(), true, &|| {
        edit_sibling(1, "var unsaved = localRecord{1,2,3}\n");
    });
    assert!(
        refused[0]["error"]
            .as_str()
            .is_some_and(|s| s.contains("escapes.go") && s.contains("unsaved")),
        "{refused:?}"
    );
    assert!(f.workspace.text("escapes.go").contains("var unsaved"));
    assert_eq!(std::fs::read_to_string(&record).unwrap(), doc.text);
    edit_sibling(2, "");
    assert_eq!(
        f.workspace.text("escapes.go"),
        std::fs::read_to_string(f.project.join("escapes.go")).unwrap()
    );

    // A build-excluded file created during the editor confirmation also
    // invalidates a preview, even if the current Go build would ignore it.
    let (_, pending) = f.host.provide_code_actions(&doc, range).pop().unwrap();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| f.host.resolve_code_action(&plugin, &doc, pending, f.inv()));
        let (pid, _) = prompt_in_window(&f, "main");
        std::fs::write(
            &sibling,
            "//go:build special\n\npackage workload\nvar future = localRecord{1,2,3}\n",
        )
        .unwrap();
        assert!(f.host.answer_prompt(&pid, Some(vec![])));
        assert!(running.join().unwrap().is_err());
    });
    assert_eq!(std::fs::read_to_string(&record).unwrap(), doc.text);
    std::fs::remove_file(&sibling).unwrap();
    let renamed = confirm_during(batch.clone(), true, &|| {
        std::fs::rename(&record, &sibling).unwrap()
    });
    assert!(renamed[0]["error"].is_string() && !record.exists());
    assert_eq!(std::fs::read_to_string(&sibling).unwrap(), doc.text);
    std::fs::rename(&sibling, &record).unwrap();
    let deleted = confirm_during(batch.clone(), true, &|| {
        std::fs::remove_file(&record).unwrap()
    });
    assert!(deleted[0]["error"].is_string() && !record.exists());
    std::fs::write(&record, &doc.text).unwrap();
    let concurrent = confirm_during(batch.clone(), true, &|| {
        edit_sibling(1, "var saved = localRecord{1,2,3}\n");
        buffers.save(sibling_id).unwrap();
    });
    assert!(concurrent[0]["error"].is_string());
    assert_eq!(std::fs::read_to_string(&record).unwrap(), doc.text);
    assert!(f.workspace.text("escapes.go").contains("var saved"));
    edit_sibling(2, "");
    buffers.save(sibling_id).unwrap();
    println!(
        "Passed changes during confirmation: dirty and saved siblings, rename, delete and new build-tagged file."
    );
    assert_eq!(confirm(batch.clone(), false)[0]["applied"], 0);
    assert_eq!(
        std::fs::read(&record).unwrap(),
        std::fs::read(repo.join("tests/workload/record.go")).unwrap()
    );
    assert_eq!(confirm(batch, true)[0]["applied"], 1);
    saved();
    assert!(
        f.workspace
            .diagnostics
            .lock()
            .values()
            .all(|items| items.is_empty())
    );
    let stored = agent("list_profiles", json!({}));
    let entries = stored["profiles"].as_array().unwrap();
    assert!(entries.len() >= 4, "{stored}");
    let imported = messages(
        json!({"op":"import","name":"reimported.pprof","index":0,"count":1,"data":hit[0]["data"]}),
    );
    let imported_id = &imported[0]["imported"]["id"];
    assert_eq!(
        messages(json!({"op":"reopen","id":imported_id}))[0]["data"],
        hit[0]["data"]
    );
    let key = entries[0]["id"].as_str().unwrap();
    let reopened = messages(json!({"op":"reopen","id":key}));
    assert!(
        reopened
            .iter()
            .any(|m| m["data"].as_str().is_some_and(|s| s.starts_with("H4sI")))
    );
    assert_eq!(
        messages(json!({"op":"hide","id":key}))[0]["history"][1]["hidden"],
        true
    );
    assert!(mcp("profile_summary", json!({"profile":key})).is_err());
    std::fs::copy(repo.join("tests/workload/cmd/sample/main.go"), &main_file).unwrap();
    let run = agent("run_with_profiler", json!({"package":"./cmd/sample"}));
    let sid = &run["session"];
    let wait_agent = |recording: bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let state = agent("list_profiled_runs", json!({}));
            let session = &state["runs"][0];
            assert_eq!(session["session"], *sid, "{state:?}");
            if session["pending"].is_null() && session["stats"]["recording"] == recording {
                break;
            }
            assert!(Instant::now() < deadline, "{state:?}");
            std::thread::sleep(Duration::from_millis(125));
        }
    };
    wait_agent(false);
    assert!(
        agent("get_profiled_run_output", json!({"session":sid}))["output"]
            .as_str()
            .unwrap()
            .contains("Sample running")
    );
    agent("start_cpu_recording", json!({"session":sid}));
    wait_agent(true);
    assert!(
        mcp(
            "take_profile",
            json!({"session":sid,"kind":"goroutinedump"})
        )
        .is_err()
    );
    agent("take_profile", json!({"session":sid,"kind":"goroutine"}));
    wait_agent(true);
    agent("stop_cpu_recording", json!({"session":sid}));
    wait_agent(false);
    let list = agent("list_profiles", json!({}));
    let cpu = &list["profiles"][0];
    assert_eq!(cpu["session"], *sid);
    assert!(cpu["name"].as_str().unwrap().starts_with("app-cpu"));
    for tool in [
        "profile_summary",
        "profile_top_frames",
        "profile_call_paths",
        "profile_source_lines",
    ] {
        let result = agent(tool, json!({"profile":cpu["id"],"limit":5}));
        assert_eq!(result["metric"], "cpu", "{result:?}");
        assert!(result["total"].as_u64().unwrap() > 0);
        if tool != "profile_summary" {
            let field = if tool == "profile_call_paths" {
                "paths"
            } else {
                "rows"
            };
            assert!(!result[field].as_array().unwrap().is_empty());
        }
    }
    assert_eq!(
        agent("stop_profiled_run", json!({"session":sid}))["status"],
        "stopped"
    );
    f.take_events();
    println!(
        "Passed both active sessions, editor costs, storage, hidden copies, agent restrictions and all 12 MCP operations."
    );
    let final_layout =
        messages(json!({"op":"analyze","kind":"layout","scope":"file","file":"record.go"}));
    assert_eq!(final_layout[0]["result"]["rows"][0]["Size"], 16);

    // The host writes one file at a time. Make the second write fail after confirmation.
    let partial = f.project.join("partial");
    std::fs::create_dir(&partial).unwrap();
    let first = partial.join("a.go");
    let second = partial.join("b.go");
    let original = "package partial\ntype first struct {\n A byte\n B int64\n C byte\n}\n";
    let other = original.replace("first", "second");
    let extra = "type extra struct {\n D byte\n E int64\n F byte\n}\n";
    std::fs::write(&first, format!("{original}{extra}")).unwrap();
    std::fs::write(&second, &other).unwrap();
    let analyze = || messages(json!({"op":"analyze","kind":"layout","package":"./partial"}));
    let preview = analyze();
    let both = json!({"op":"apply","report":preview[0]["report"],"rows":[0,1,2]});
    let permissions = std::fs::metadata(&second).unwrap().permissions();
    let partial_result = confirm_during(both.clone(), true, &|| {
        let mut locked = permissions.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(&second, locked).unwrap();
    });
    std::fs::set_permissions(&second, permissions).unwrap();
    let updated = std::fs::read_to_string(&first).unwrap();
    assert!(updated.contains(" B int64\n A byte") && updated.contains(" E int64\n D byte"));
    assert_eq!(std::fs::read_to_string(&second).unwrap(), other);
    assert_eq!(partial_result[0]["applied"], 2, "{partial_result:?}");
    let error = partial_result[0]["error"].as_str().unwrap();
    assert!(error.contains("partial/a.go") && error.contains("partial/b.go"));
    assert!(
        messages(both)[0]["error"]
            .as_str()
            .unwrap()
            .contains("expired")
    );
    let retry = analyze();
    let rows = retry[0]["result"]["rows"].as_array().unwrap();
    let remaining = rows.iter().position(|row| row["Editable"] == true).unwrap();
    assert_eq!(rows[remaining]["Name"], "second");
    // Reopen the same directory without changing the files. A matching source
    // revision alone must not resurrect the old hover or pending batch.
    assert_eq!(messages(annotations)[0]["functions"], 1);
    assert!(eventually(|| !hover(&go_doc).is_empty()));
    f.host.project_closed(&f.project, "main");
    assert!(eventually(|| hover(&go_doc).is_empty()));
    let stale = messages(json!({"op":"apply","report":retry[0]["report"],"rows":[remaining]}));
    assert!(stale[0]["error"].as_str().unwrap().contains("expired"));
    assert_eq!(std::fs::read_to_string(&second).unwrap(), other);
    assert_eq!(
        messages(json!({"op":"reopen","id":cpu["id"]}))[0]["entry"]["id"],
        cpu["id"]
    );
    assert_eq!(messages(json!({"op":"purge"}))[0]["history"], json!([]));
    println!("Passed project close with expired editor results and retained profile recovery.");

    // Two windows can import different files called cpu.pprof into one project.
    // A long string table entry spans both chunks, so a splice is still valid protobuf.
    let chunk = 256 << 10;
    let profiles = [b'a', b'b'].map(|byte| {
        let mut data =
            b"\x0a\x04\x08\x01\x10\x02\x32\x00\x32\x03cpu\x32\x02ns\x32\x80\x80\x10".to_vec();
        data.resize(data.len() + chunk, byte);
        data
    });
    for index in 0..2 {
        for (i, data) in profiles.iter().enumerate() {
            let token = 120 + i;
            let part = data.chunks(chunk).nth(index).unwrap();
            let result = messages(json!({"op":"import","token":token,"name":"cpu.pprof",
                "index":index,"count":2,"data":STANDARD.encode(part)}));
            if index == 0 {
                assert!(result.is_empty());
                continue;
            }
            assert_eq!(result[0]["token"], token);
            let key = &result[0]["imported"]["id"];
            assert!(key.is_string(), "{result:?}");
            let reopened = messages(json!({"op":"reopen","id":key}));
            assert!(
                reopened[0]["data"] == STANDARD.encode(data),
                "saved bytes came from another import"
            );
        }
    }
    assert_eq!(messages(json!({"op":"purge"}))[0]["history"], json!([]));
    println!("Passed byte-exact recovery of interleaved same-name imports.");
    let retry = analyze();
    assert_eq!(retry[0]["result"]["rows"][remaining]["Name"], "second");
    let apply = json!({"op":"apply","report":retry[0]["report"],"rows":[remaining]});
    assert_eq!(confirm(apply, true)[0]["applied"], 1);
    assert!(
        std::fs::read_to_string(&second)
            .unwrap()
            .contains(" B int64\n A byte")
    );
    println!("Passed partial write, expired preview and recovery with a fresh analysis.");
    assert!(
        std::process::Command::new("go")
            .args(["test", "./..."])
            .current_dir(&f.project)
            .status()
            .unwrap()
            .success()
    );
    println!(
        "Passed nested/file/project/Git scopes, source maps, save warning, editor quick fix, stale/cancel/apply, 24 -> 16 bytes, go test."
    );
}

// Exercise the SDK's workspace edit and Undo implementation with the actual quick fix.
fn check_layout_undo(path: &Path, original: &str, edits: Vec<(PathBuf, Vec<ide_core::TextEdit>)>) {
    let undo = Arc::new(Mutex::new(None));
    let recorded = undo.clone();
    let docs = ide_workspace::Documents::new(
        Arc::new(move |event| {
            if let ide_core::IdeEvent::WorkspaceEditApplied { id, .. } = event {
                *recorded.lock() = Some(id);
            }
        }),
        Box::new(|_, _| ide_core::LanguageId::new("go")),
    );
    let doc = docs.open(path).unwrap().id;
    assert_eq!(edits.len(), 1);
    let (target, edits) = edits.into_iter().next().unwrap();
    assert_eq!(target, path);
    let mut edit = ide_core::WorkspaceEdit {
        files: vec![ide_core::FileEdit::Edit {
            path: target.into(),
            edits,
            version: Some(docs.version(doc).unwrap().try_into().unwrap()),
        }],
        ..Default::default()
    };
    docs.prepare_workspace_edit(&mut edit).unwrap();
    docs.apply_workspace_edit(&edit).unwrap();
    let changed = docs.text_of(path).unwrap();
    assert!(changed.contains("\tCounter int64\n\tFlag    byte"));
    let id = undo.lock().unwrap();
    docs.undo_workspace_edit(id).unwrap();
    assert_eq!(docs.text_of(path).unwrap(), original);
    docs.redo_workspace_edit(id).unwrap();
    assert_eq!(docs.text_of(path).unwrap(), changed);
    docs.undo_workspace_edit(id).unwrap();
    let newer = format!("{original}// subsequent edit\n");
    docs.replace_all(doc, &newer).unwrap();
    assert!(docs.apply_workspace_edit(&edit).is_err());
    assert_eq!(docs.text_of(path).unwrap(), newer);
    assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    println!("Passed workspace quick fix, Undo, Redo and stale edit refusal.");
}

// Separate temporary installation so lifecycle transitions never touch the user's IDE.
#[test]
fn go_profiler_release_test_lifecycle() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use semver::Version;
    use serde_json::json;
    let mut f = fixture(Limits::default());
    let id = "norosaroyan.go-profiler";
    let signed = std::env::var("GO_PROFILER_MARKET_INDEX").ok();
    if let Some(url) = &signed {
        f.host.set_market_url(Some(url.clone()));
        f.host.refresh_market().unwrap();
    }
    let unpack = |archive: std::ffi::OsString| {
        let path = f.host.unpack_package(&PathBuf::from(archive)).unwrap();
        if signed.is_some() {
            let preview = f.host.preview_install(&path).unwrap();
            assert!(!preview.unsigned && !preview.signer_changed);
            assert_eq!(preview.publisher.as_deref(), Some("norosaroyan"));
        }
        let info = f.install(&path);
        f.host.release_package_preview(&path);
        assert!(info.error.is_none(), "{:?}", info.error);
        info
    };
    let message = |f: &Fixture, root: &Path, body: serde_json::Value| {
        f.host
            .view_event(
                id,
                "profiler",
                ide_plugin::ViewEvent::Message {
                    text: body.to_string(),
                },
                Invocation {
                    workspace_root: Some(root.into()),
                    client: Some(if root == f.project { "main" } else { "other" }.into()),
                    ..f.inv()
                },
            )
            .unwrap();
        f.take_events()
            .into_iter()
            .find_map(|(_, e)| match e {
                PluginEvent::ViewMessage { message, .. } => {
                    Some(serde_json::from_str::<serde_json::Value>(&message).unwrap())
                }
                _ => None,
            })
            .expect("missing lifecycle reply")
    };
    let previous = std::env::var_os("GO_PROFILER_PREVIOUS_ARCHIVE").map(unpack);
    // Let the last published plugin create the index and profile in its own store.
    let retained = previous
        .as_ref()
        .filter(|old| old.version == "0.9.1")
        .map(|_| {
            f.workspace.settings.lock().insert(
                id.into(),
                serde_json::from_value(json!({"retainProfiles":true})).unwrap(),
            );
            let data =
                STANDARD.encode(std::fs::read(std::env::var("GO_HEAP_FILE").unwrap()).unwrap());
            let saved = message(
                &f,
                &f.project,
                json!({
                    "op":"import","name":"before-upgrade.pprof","index":0,"count":1,"data":data
                }),
            );
            assert!(saved["imported"]["id"].is_string(), "{saved}");
            (saved["imported"].clone(), data)
        });
    let archive = std::env::var_os("GO_PROFILER_ARCHIVE").unwrap();
    let info = unpack(archive.clone());
    if let Some(old) = previous {
        assert_eq!(old.id, info.id);
        // The desktop updater ignores prerelease suffixes.
        let numeric = |version: &str| {
            let v = Version::parse(version).unwrap();
            (v.major, v.minor, v.patch)
        };
        assert!(numeric(&info.version) > numeric(&old.version));
        if let Some((entry, data)) = &retained {
            let reopen = || message(&f, &f.project, json!({"op":"reopen","id":entry["id"]}));
            assert_eq!(reopen()["data"], *data);
            assert_eq!(f.host.roll_back_update(id).unwrap().version, old.version);
            assert_eq!(reopen()["data"], *data);
            assert_eq!(unpack(archive).version, info.version);
            println!("Passed profile recovery after rollback and reinstallation.");
        }
        println!(
            "Passed package upgrade from {} to {}.",
            old.version, info.version
        );
    }

    f.host.shutdown();
    let events = f.events.clone();
    let sink = move |client: Option<&str>, e| events.lock().push((client.map(str::to_owned), e));
    f.host = PluginHost::new(f.plugins_dir.clone(), Arc::new(sink), Limits::default()).unwrap();
    f.host.set_workspace(Some(f.workspace.clone()));
    f.host.load_all();
    f.host.startup_finished();
    assert_eq!(f.host.info_of(id).unwrap().version, info.version);
    let msg = |body| message(&f, &f.project, body);
    let other = f.project.with_file_name("project-b");
    std::fs::create_dir(&other).unwrap();
    f.workspace.other_roots.lock().push(other.clone());
    if let Some((entry, data)) = retained {
        let reopen = json!({"op":"reopen","id":entry["id"]});
        assert_eq!(msg(json!({"op":"history"}))["history"], json!([entry]));
        assert_eq!(
            message(&f, &other, json!({"op":"history"}))["history"],
            json!([])
        );
        assert!(message(&f, &other, reopen.clone())["error"].is_string());
        assert_eq!(msg(reopen)["data"], data);
        println!("Passed host restart, project isolation and byte-exact 0.9.1 profile recovery.");
    }
    let skills = || f.host.skill_dirs(Some(&f.project), true);
    let dirs = skills();
    assert_eq!(dirs.len(), 1, "{:?}", info.warnings);
    let discovered = ide_agent::skills::discover_skills_with_plugins(
        std::slice::from_ref(&f.project),
        None,
        &dirs,
    );
    assert!(
        discovered.iter().any(|skill| skill.name == "go-profiler"
            && skill.source == ide_agent::AgentSkillSource::Plugin)
    );
    let idle = || f.host.view_badges_snapshot("main").is_empty();
    std::fs::write(
        f.project.join("go.mod"),
        "module example.org/lifecycle\n\ngo 1.24\n",
    )
    .unwrap();
    let main = f.project.join("main.go");
    std::fs::write(
        &main,
        r#"package main
import ("fmt"; "strings"; "time")
func main() {
    fmt.Print(strings.Repeat("x", 2 << 20))
    fmt.Println("last line")
    for { time.Sleep(time.Second) }
}
"#,
    )
    .unwrap();
    let launch = || msg(json!({"op":"launch","package":".","args":[]}));
    let assert_session_cleared = || {
        let files = f.plugins_dir.join(".data").join(id).join("files");
        for file in std::fs::read_dir(files).unwrap() {
            let file = file.unwrap();
            if file.file_name().to_string_lossy().starts_with("session-") {
                assert_eq!(file.metadata().unwrap().len(), 0, "{:?}", file.path());
            }
        }
    };
    let conflict = f.project.join("zz_openidea_profiler_cpu_windows.go");
    std::fs::write(&conflict, "package main\n").unwrap();
    assert!(launch()["error"].as_str().unwrap().contains("conflicts"));
    std::fs::remove_file(conflict).unwrap();
    assert_session_cleared();
    let start = || {
        let result = launch();
        assert!(result["live"].is_object(), "{}", result["error"]);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let state = msg(json!({"op":"poll","restore":true}));
            assert!(
                state["error"].is_null() && state["live"]["exit"].is_null(),
                "{}",
                state["error"]
            );
            if let Some(pid) = state["live"]["stats"]["pid"].as_u64() {
                let output = state["live"]["output"].as_str().unwrap();
                if output.ends_with("last line\n") {
                    assert!(output.len() <= 65536 && !idle());
                    return pid;
                }
            }
            assert!(Instant::now() < deadline, "no final output and stats");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let assert_exited = |pid: u64| {
        #[cfg(unix)]
        assert!(
            pid > 1
                && eventually(|| !std::process::Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .output()
                    .unwrap()
                    .status
                    .success()),
            "workload {pid} survived"
        );
    };
    let stopped = |pid: u64| {
        assert!(idle());
        assert_exited(pid);
        assert_session_cleared();
    };
    let pid = start();
    // Closing a project in a live IDE is separate from tearing down the window.
    // Leave a dump waiting for the webview so cleanup cannot depend on a poll.
    std::fs::copy(f.project.join("go.mod"), other.join("go.mod")).unwrap();
    std::fs::write(
        other.join("main.go"),
        "package main\nimport \"time\"\nfunc main(){for {time.Sleep(time.Second)}}\n",
    )
    .unwrap();
    let second = |body| message(&f, &other, body);
    let launch_b = second(json!({"op":"launch","package":".","args":[]}));
    let run = launch_b["live"]["id"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let other_pid = loop {
        let state = second(json!({"op":"poll"}));
        if let Some(pid) = state["live"]["stats"]["pid"].as_u64() {
            break pid;
        }
        assert!(
            state["live"]["exit"].is_null() && Instant::now() < deadline,
            "{state}"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let capture = second(json!({"op":"snapshot","kind":"goroutinedump"}));
    let snapshot = f
        .plugins_dir
        .join(".data")
        .join(id)
        .join("files")
        .join(format!("session-{run}.snapshot"));
    assert!(capture["live"].is_object(), "{capture}");
    let size = || snapshot.metadata().ok().map(|m| m.len());
    if capture["live"]["waiting"] == true {
        assert!(eventually(|| size().is_some_and(|n| n > 0)));
    }
    f.workspace.other_roots.lock().clear();
    f.host.project_closed(&other, "other");
    assert_exited(other_pid);
    assert!(eventually(|| size() == Some(0)));
    assert_eq!(msg(json!({"op":"poll"}))["live"]["stats"]["pid"], pid);
    f.workspace.other_roots.lock().push(other.clone());
    assert_eq!(second(json!({"op":"poll"}))["ended"], true);
    println!("Passed project close with an unread dump, independent live run and clean reopen.");
    msg(json!({"op":"snapshot","kind":"record"}));
    assert!(eventually(
        || msg(json!({"op":"poll"}))["live"]["stats"]["recording"] == true
    ));
    assert_eq!(msg(json!({"op":"stop"}))["ended"], true);
    stopped(pid);
    f.host.set_capability(id, "events", false).unwrap();
    let pid = start();
    assert_eq!(msg(json!({"op":"stop"}))["ended"], true);
    stopped(pid);
    f.host.set_capability(id, "events", true).unwrap();
    println!("Passed launch, manual stop and cleanup with events declined.");
    let pid = start();
    f.host.set_capability(id, "process:go", false).unwrap();
    stopped(pid);
    let denial = launch();
    assert_eq!(denial["denied"], true, "{denial}");
    assert!(idle());
    assert_session_cleared();
    f.host.set_capability(id, "process:go", true).unwrap();
    let pid = start();
    f.host.set_enabled(id, false).unwrap();
    stopped(pid);
    assert!(skills().is_empty());
    f.host.set_enabled(id, true).unwrap();
    assert_eq!(skills().len(), 1);
    let pid = start();
    f.host.reload(id).unwrap();
    stopped(pid);
    assert_eq!(msg(json!({"op":"poll"}))["ended"], true);
    std::fs::write(&main, "package main\nfunc main(){println(\"short run\")}\n").unwrap();
    let mut result = launch();
    let deadline = Instant::now() + Duration::from_secs(30);
    while result["live"]["exit"].is_null() {
        assert!(
            Instant::now() < deadline && result["error"].is_null(),
            "{result}"
        );
        std::thread::sleep(Duration::from_millis(100));
        result = msg(json!({"op":"poll","restore":true}));
    }
    assert_eq!(result["live"]["exit"], 0);
    assert!(
        result["live"]["output"]
            .as_str()
            .unwrap()
            .contains("short run")
    );
    assert!(idle());
    assert_session_cleared();
    f.host.uninstall(id).unwrap();
    assert!(skills().is_empty() && f.host.info_of(id).is_err());
    println!(
        "Passed skill discovery, 2 MiB output, CPU stop, revoke, deny, regrant, disable, reload, process cleanup, natural exit and uninstall."
    );
}
