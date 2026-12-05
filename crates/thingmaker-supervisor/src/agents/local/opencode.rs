//! Native OpenCode ACP backed by the local Ollama server.
use super::{LocalTarget, ollama};
use crate::agents::{PermissionStance, claude::launch::ClaudeLaunchOptions, versions};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub fn binary() -> Result<PathBuf, String> {
    let exe = if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    };
    let mut roots: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    if let Some(home) = std::env::home_dir() {
        roots.extend([home.join(".opencode/bin"), home.join("AppData/Roaming/npm")]);
        roots.extend(
            crate::agents::claude::launch::npm_prefixes(&home)
                .into_iter()
                .map(|dir| dir.join("bin")),
        );
    }
    roots.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    for root in roots.into_iter().filter(|root| root.is_absolute()) {
        for path in [
            root.join(exe),
            root.join("node_modules/opencode-ai/bin").join(exe),
            root.join("../lib/node_modules/opencode-ai/bin").join(exe),
        ] {
            if path.is_file() {
                // Unix npm's command is a JS launcher. Use its native sibling.
                let real = dunce::canonicalize(&path).unwrap_or(path);
                if real.ends_with("opencode-ai/bin/opencode")
                    && real.with_file_name("opencode.exe").is_file()
                {
                    return Ok(real.with_file_name("opencode.exe"));
                }
                return Ok(real);
            }
        }
    }
    Err("OpenCode was not found. Install opencode-ai or the OpenCode CLI.".into())
}

pub fn conversation_exists(home: &Path, root: &Path, id: &str) -> bool {
    if !id.starts_with("ses_") {
        return false;
    }
    let path = home.join("opencode/data/opencode/opencode.db");
    let Ok(db) =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return false;
    };
    db.query_row("SELECT directory FROM session WHERE id = ?1", [id], |row| {
        row.get::<_, String>(0)
    })
    .ok()
    .is_some_and(|dir| {
        Path::new(&dir)
            .canonicalize()
            .ok()
            .zip(root.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    })
}

pub fn environment(local: &LocalTarget, options: &ClaudeLaunchOptions) -> Vec<(String, String)> {
    let base = local.home.join("opencode");
    let model = format!("ollama/{}", local.served);
    let prompt = options.append_system_prompt.as_deref().unwrap_or("");
    let readonly = options.permission_mode == PermissionStance::ReadOnly;
    let mut permission = json!({"task":"deny","skill":"deny"});
    if options.local_access == super::LocalAccess::Sandbox {
        permission["webfetch"] = json!("deny");
        permission["websearch"] = json!("deny");
    }
    if readonly {
        permission["edit"] = json!("deny");
        permission["bash"] = json!("deny");
    }
    // The member catalog stages selected skill files. The agent reads those
    // files through its normal read tool, including supporting files.
    for plugin in &options.resource_plugins {
        permission["external_directory"][format!(
            "{}/**",
            plugin
                .to_string_lossy()
                .replace(r"\\?\", "")
                .replace('\\', "/")
        )] = json!("allow");
    }
    let mut servers = serde_json::Map::new();
    if let Some((_, mcps)) = &options.resources {
        for (name, spec) in mcps {
            let value = if let Some(program) = spec["command"].as_str() {
                let mut command = vec![json!(program)];
                command.extend(spec["args"].as_array().into_iter().flatten().cloned());
                json!({"type":"local","command":command,"environment":spec["env"].as_object().cloned().unwrap_or_default()})
            } else {
                json!({"type":"remote","url":spec["url"],"headers":spec["headers"].as_object().cloned().unwrap_or_default(),"oauth":false})
            };
            servers.insert(name.to_owned(), value);
        }
    }
    let mut model_config = json!({"name": local.model, "limit": {"context": local.window, "output": local.window / 4}});
    if let Some(default) = options.local_thinking.default.as_deref() {
        model_config["options"] = json!({ "reasoningEffort": ollama::Thinking::openai(default) });
        model_config["variants"] = Value::Object(options.local_thinking.levels.iter().map(|value| {
            (value.clone(), json!({ "reasoningEffort": ollama::Thinking::openai(value) }))
        }).collect());
    }
    let config = json!({
        "enabled_providers":["ollama"],"model":model,"small_model":model,
        "provider":{"ollama":{"npm":"@ai-sdk/openai-compatible","name":"Ollama",
            "options":{"baseURL":format!("{}/v1",ollama::address().trim_end_matches('/'))},
            "models":{(local.served.clone()):model_config}}},
        "mcp":servers,"permission":permission,"share":"disabled","autoupdate":false,
        "default_agent":if readonly {"plan"} else {"build"},
        "agent":{"build":{"prompt":prompt},"plan":{"prompt":prompt}}
    });
    let mut env = vec![
        ("OPENCODE_CONFIG_CONTENT".into(), config.to_string()),
        (
            "OPENCODE_SERVER_PASSWORD".into(),
            uuid::Uuid::new_v4().to_string(),
        ),
    ];
    for (key, dir) in [
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
        ("OPENCODE_CONFIG_DIR", "config/opencode"),
        ("HOME", "home"),
        ("USERPROFILE", "home"),
        ("TEMP", "tmp"),
        ("TMP", "tmp"),
    ] {
        env.push((key.into(), base.join(dir).to_string_lossy().into_owned()));
    }
    for flag in [
        "PROJECT_CONFIG",
        "EXTERNAL_SKILLS",
        "CLAUDE_CODE",
        "MODELS_FETCH",
        "AUTOUPDATE",
        "LSP_DOWNLOAD",
        "DEFAULT_PLUGINS",
    ] {
        env.push((format!("OPENCODE_DISABLE_{flag}"), "1".into()));
    }
    env
}

fn run_cli(binary: &Path, argument: &str, timeout: Duration) -> Result<String, String> {
    let mut command = std::process::Command::new(binary);
    command.current_dir(std::env::temp_dir()).arg(argument);
    let (ok, output) = versions::run_capturing(command, timeout)?;
    if ok { Ok(output) } else { Err(output) }
}

fn installed_version(binary: &Path) -> Result<String, String> {
    versions::version_in(&run_cli(binary, "--version", Duration::from_secs(15))?)
        .ok_or_else(|| "Invalid OpenCode version".into())
}

pub fn agent_binary(_access: super::LocalAccess) -> Result<PathBuf, String> {
    let binary = binary()?;
    #[cfg(windows)]
    if _access == super::LocalAccess::Sandbox && installed_version(&binary)? == "1.18.19" {
        return Err("OpenCode 1.18.19 stalls inside Windows private mode. Update OpenCode in Providers > Local Models. Gemma has been verified with 1.19.6.".into());
    }
    Ok(binary)
}

pub fn version(update: bool) -> Result<Value, String> {
    let binary = binary()?;
    if update {
        // npm can have several global prefixes. Update the one we launch.
        if let Some(package) = binary
            .ancestors()
            .find(|dir| dir.ends_with("node_modules/opencode-ai"))
        {
            let modules = package.parent().ok_or("Missing npm package directory")?;
            let mut prefix = modules.parent().ok_or("Missing global npm prefix")?;
            if prefix.ends_with("lib") {
                prefix = prefix.parent().ok_or("Missing npm prefix")?;
            }
            let tools = std::env::home_dir()
                .and_then(|home| versions::find_toolchain(&home))
                .ok_or(versions::NODE_MISSING)?;
            let mut cmd = std::process::Command::new(tools.node);
            cmd.arg(tools.npm_cli)
                .args(["install", "--global", "--prefix"])
                .arg(prefix)
                .args(["--no-fund", "--no-audit", "opencode-ai@latest"]);
            let (ok, output) = versions::run_capturing(cmd, versions::UPDATE_TIMEOUT)?;
            if !ok {
                return Err(output);
            }
        } else {
            run_cli(&binary, "upgrade", versions::UPDATE_TIMEOUT)?;
        }
    }
    let installed = installed_version(&binary)?;
    let latest = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?
        .get("https://registry.npmjs.org/opencode-ai/latest")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json::<Value>())
        .map_err(|e| e.to_string())?;
    let latest = latest["version"]
        .as_str()
        .ok_or("Missing OpenCode release version")?;
    Ok(
        json!({"installed":installed,"latest":latest,"updateAvailable":versions::newer(latest,&installed)}),
    )
}

#[test]
#[ignore = "PATH must point to a disposable outdated global opencode-ai installation"]
fn updates_disposable_opencode() {
    let prefix =
        std::env::var_os("THINGMAKER_TEST_OPENCODE_PREFIX").expect("disposable npm prefix");
    assert!(
        binary()
            .unwrap()
            .starts_with(dunce::canonicalize(prefix).unwrap())
    );
    let before = version(false).unwrap();
    assert_eq!(before["updateAvailable"], true);
    let after = version(true).unwrap();
    assert_eq!(after["installed"], before["latest"]);
    assert_eq!(after["updateAvailable"], false);
    eprintln!("OpenCode {} -> {}", before["installed"], after["installed"]);
}
