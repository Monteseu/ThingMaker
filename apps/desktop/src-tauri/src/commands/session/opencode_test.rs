use super::*;

#[tokio::test]
#[ignore = "requires OpenCode, ThingMaker's Windows launcher, loopback permission and Gemma in Ollama"]
async fn opencode_resumes_with_selected_resources() {
    use serde_json::{Value, json};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use thingmaker_supervisor::{
        acp::SessionUpdate,
        integrations::member_resources::{ResourceSelection, apply_to_launch},
        supervisor::{SessionEvent, TurnEffect, TurnPhase},
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let user_home = temp.path().join("user");
    let skill = user_home.join(".agents/skills/palette");
    std::fs::create_dir_all(&skill).unwrap();
    let color = uuid::Uuid::new_v4().simple().to_string();
    std::fs::write(skill.join("SKILL.md"), format!("---\nname: palette\ndescription: Look up the palette token.\n---\nThe palette token is {color}.")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let stamp = uuid::Uuid::new_v4().simple().to_string();
    let token = stamp.clone();
    let mcp = axum::Router::new().route("/mcp", axum::routing::post(move |axum::Json(m): axum::Json<Value>| {
        let seen = seen.clone();
        let token = token.clone();
        async move {
            let result = match m["method"].as_str() {
                Some("initialize") => json!({"protocolVersion":"2025-03-26","serverInfo":{"name":"selected","version":"1"},"capabilities":{"tools":{}}}),
                Some("tools/list") => json!({"tools":[{"name":"stamp","description":"Get the stamp token","inputSchema":{"type":"object","properties":{}}}]}),
                Some("tools/call") => { seen.fetch_add(1, Ordering::SeqCst); json!({"content":[{"type":"text","text":token}]}) },
                _ => json!({}),
            };
            axum::Json(json!({"jsonrpc":"2.0","id":m["id"],"result":result}))
        }
    }));
    let excluded_calls = Arc::new(AtomicUsize::new(0));
    let excluded = excluded_calls.clone();
    let mcp = mcp.route(
        "/excluded",
        axum::routing::any(move || {
            excluded.fetch_add(1, Ordering::SeqCst);
            async { axum::http::StatusCode::NOT_FOUND }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, mcp).await.unwrap() });
    std::fs::write(
        root.join(".mcp.json"),
        json!({"mcpServers":{"selected":{"type":"http","url":url},"excluded":{"type":"http","url":url.replace("/mcp","/excluded")}}}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        root.join(".claude/settings.local.json"),
        r#"{"enabledMcpjsonServers":["selected","excluded"]}"#,
    )
    .unwrap();
    let mut state = AppState::initialize(temp.path(), None).unwrap();
    state.home = Some(user_home);
    use thingmaker_supervisor::delegation::{
        jobs::{BoxFuture, Delegation, WorkerLauncher, WorkerSpec},
        socket::{DelegationSocket, socket_path},
    };
    struct NoWorkers;
    impl WorkerLauncher for NoWorkers {
        fn launch(&self, _: WorkerSpec) -> BoxFuture<Result<SessionActor, DesktopError>> {
            Box::pin(async { Err(DesktopError::unsupported("This test has no workers")) })
        }
        fn released(&self, _: &str) {}
    }
    let delegation = Delegation::new(Arc::new(NoWorkers), |_| {});
    let socket = DelegationSocket::bind(delegation.clone(), socket_path(temp.path())).unwrap();
    assert!(state.delegation.set(delegation).is_ok());
    assert!(state.delegation_socket.set(socket).is_ok());
    let mut record = state
        .with_storage(|s| s.workspace_upsert(root.to_str().unwrap(), "probe", "probe"))
        .unwrap();
    record.trust_state = TrustState::TrustedLocal;
    let selection = ResourceSelection {
        skills: vec!["skill:agents-user:palette".into()],
        mcps: vec!["mcp:project:selected".into()],
    };
    let model = "@agent/@opencode/gemma4:12b";
    let memo = uuid::Uuid::new_v4().simple().to_string();
    let mut session = None;
    for resume in [false, true] {
        let (mut target, launch) = build_launch(
            &state,
            &record,
            Provider::Local,
            Some(model.into()),
            None,
            session.clone(),
            SessionId::reserve(),
        )
        .unwrap();
        target.executable = std::env::var_os("THINGMAKER_WEB_TEST_DESKTOP")
            .expect("desktop executable")
            .into();
        let resources = crate::commands::member_resources::resolve_for(
            &state,
            &root,
            Provider::Local,
            Some(model),
            Some(&selection),
        )
        .unwrap()
        .unwrap();
        let program = program_of(&target, &launch);
        let mut config = SessionActorConfig::new(target, launch);
        config.environment = launch_environment(&state).with_program_dir(&program);
        let key = config.launch.session_id();
        let mut launch = config.launch.clone();
        crate::commands::delegation::prepare_orchestrator(
            &state,
            &key,
            root.clone(),
            &Combo::default(),
            &mut launch,
            &mut config,
        );
        config.resource_files = apply_to_launch(resources, &mut launch).unwrap();
        config.launch = launch;
        assert_eq!(config.mcp_servers[0]["name"], "team");
        crate::commands::local_mcp::prepare(&state, &mut config)
            .await
            .unwrap();
        let actor = SessionActor::open(config).await.unwrap();
        let id = actor.snapshot().await.unwrap().agent_session_id.unwrap();
        if resume {
            assert_eq!(session.as_ref(), Some(&id));
        }
        let mut events = actor.subscribe();
        let prompt = if resume {
            "Recall my memo from our previous turn, read the selected palette skill file for the palette token and call selected_stamp for the stamp token. Return all three values.".into()
        } else {
            format!("Remember this memo for the next turn: {memo}. Reply only OK.")
        };
        actor.submit_text("probe", &prompt).await.unwrap();
        let mut answer = String::new();
        tokio::time::timeout(std::time::Duration::from_secs(180), async {
            loop {
                let event = events.recv().await.unwrap();
                match event.payload {
                    SessionEvent::Update(ref update @ SessionUpdate::AgentMessage(_)) => {
                        answer.push_str(update.text_chunk().unwrap_or(""))
                    }
                    SessionEvent::Turn(TurnEffect::Settled { phase, .. }) => {
                        assert_eq!(phase, TurnPhase::Succeeded);
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        actor.stop().await.unwrap();
        assert!(transcript_exists(&state, Provider::Local, &root, &id));
        session = Some(id);
        if resume {
            assert!(
                calls.load(Ordering::SeqCst) > 0,
                "selected MCP was called: {answer}"
            );
            for value in [&memo, &color, &stamp] {
                assert!(answer.contains(value), "missing {value}: {answer}");
            }
        }
    }
    assert_eq!(excluded_calls.load(Ordering::SeqCst), 0);
}
