use super::*;

#[tokio::test]
#[ignore = "requires OpenCode, ThingMaker's Windows launcher, loopback permission and Gemma in Ollama"]
async fn opencode_resumes_with_selected_resources() {
    check_access("@agent/@opencode/gemma4:12b", LocalAccess::Sandbox).await;
}

#[tokio::test]
#[ignore = "requires installed local harnesses, Gemma and the Windows sandbox launcher"]
async fn gemma_local_permissions() {
    let model = std::env::var("THINGMAKER_TEST_AGENT_MODEL")
        .unwrap_or_else(|_| "@agent/@opencode/gemma4:12b".into());
    for access in [LocalAccess::User, LocalAccess::Sandbox] {
        check_access(&model, access).await;
    }
}

async fn check_access(model: &str, access: LocalAccess) {
    use serde_json::{Value, json};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use thingmaker_supervisor::{
        acp::SessionUpdate,
        integrations::member_resources::ResourceSelection,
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
    let record = state
        .with_storage(|s| s.workspace_upsert(root.to_str().unwrap(), "probe", "probe"))
        .unwrap();
    state
        .with_storage(|s| {
            s.setting_set(
                thingmaker_supervisor::agents::local::WINDOW_SETTING,
                "gemma4:12b",
                &262144_u64,
            )
        })
        .unwrap();
    let selection = ResourceSelection {
        skills: vec!["skill:agents-user:palette".into()],
        mcps: vec!["mcp:project:selected".into()],
        ..Default::default()
    };
    let verify_resources = model.contains("@opencode/");
    let memo = format!("FARO-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let mut session = None;
    for resume in [false, true] {
        let mode = match &session {
            Some(id) => OpenRequestMode::Resume {
                session_id: String::clone(id),
            },
            None => OpenRequestMode::New,
        };
        let opened = open_session(
            OpenRequest {
                fork_source: None,
                account_id: None,
                workspace_id: record.id.clone(),
                mode,
                provider: Some(Provider::Local),
                model: (!resume).then(|| model.into()),
                reasoning_effort: None,
                resources: (!resume).then(|| {
                    if verify_resources {
                        selection.clone()
                    } else {
                        ResourceSelection::default()
                    }
                }),
                // On resume even a contradictory caller value must lose to the saved mode.
                local_access: if !resume {
                    access
                } else if access == LocalAccess::Sandbox {
                    LocalAccess::User
                } else {
                    LocalAccess::Sandbox
                },
                combo: None,
                side_of: None,
                fork_at: None,
            },
            &state,
        )
        .await
        .unwrap();
        assert_eq!(opened.snapshot.local_access, Some(access));
        eprintln!(
            "{model}: {} with {access:?} access",
            if resume { "resumed" } else { "started" }
        );
        let actor = state.actor(&opened.handle.id).unwrap();
        let id = opened.snapshot.agent_session_id.unwrap();
        if resume {
            assert_eq!(session.as_ref(), Some(&id));
            let history = actor.history(0, 1000).await.unwrap();
            assert!(history.iter().any(|e| matches!(&e.payload, SessionEvent::Update(SessionUpdate::UserMessage(message)) if serde_json::to_string(message).unwrap().contains(&memo))), "original message missing from replay");
        }
        let mut events = actor.subscribe();
        let prompt = if resume && !verify_resources {
            "Give the exact verification code beginning with FARO from my previous user message. Reply only with that code.".into()
        } else if resume {
            "Recall my memo from our previous turn, read the selected palette skill file for the palette token and call selected_stamp for the stamp token. Return all three values.".into()
        } else {
            format!(
                "My verification code is {memo}. Remember it for my next turn and repeat it now."
            )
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
        crate::commands::delegation::release(&state, &opened.handle.id).await;
        actor.stop().await.unwrap();
        state.remove_actor(&opened.handle.id);
        assert!(transcript_exists(&state, Provider::Local, &root, &id));
        session = Some(id);
        if resume {
            assert!(answer.contains(&memo), "lost conversation: {answer}");
        }
        if resume && verify_resources {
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
