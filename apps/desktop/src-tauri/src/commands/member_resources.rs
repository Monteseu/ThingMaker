//! Shared Claude/Codex member-resource catalog. Server secrets stay in Rust.
use std::path::{Path, PathBuf};
use serde::Serialize;
use tauri::State;
use thingmaker_supervisor::{DesktopError, agents::{Provider, accounts}, delegation::WorkerSlot,
    integrations::member_resources::{self, ResourceCatalog, ResolvedResources}};
use thingmaker_supervisor::agents::local::{AgentHarness, LocalAccess};
use crate::state::AppState;
use super::{CommandResult, storage_error};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    #[serde(flatten)]
    catalog: ResourceCatalog,
    problem: Option<String>,
}

fn catalog_for(state: &AppState, root: Option<&Path>) -> CommandResult<ResourceCatalog> {
    let home = state.home.as_deref().ok_or_else(|| DesktopError::not_ready("HOME is not set"))?;
    let folder = state.account_folder(Provider::Claude, None).or_else(|| accounts::main_folder(Provider::Claude, home))
        .ok_or_else(|| DesktopError::not_ready("Claude account folder is unavailable"))?;
    let codex_folder = state.account_folder(Provider::Codex, None).or_else(|| accounts::main_folder(Provider::Codex, home))
        .ok_or_else(|| DesktopError::not_ready("Codex account folder is unavailable"))?;
    member_resources::catalog_with_homes(home, &folder, &codex_folder, root)
}

fn catalog_provider(harness: AgentHarness) -> Provider {
    match harness { AgentHarness::Claude => Provider::Claude, AgentHarness::Codex => Provider::Codex, AgentHarness::Opencode => Provider::Local }
}

fn check_harness(state: &AppState, harness: AgentHarness, local: bool, access: LocalAccess) -> CommandResult<()> {
    if harness == AgentHarness::Opencode {
        return thingmaker_supervisor::agents::local::opencode::agent_binary(access).map(|_| ()).map_err(DesktopError::not_ready)
    }
    let resolved = state.resolve_provider(catalog_provider(harness))?;
    if harness == AgentHarness::Codex { return Ok(()) }
    let script = resolved.prefix_args.first().ok_or_else(|| DesktopError::not_ready("Claude ACP adapter script is unavailable"))?;
    member_resources::check_harness(Path::new(script), local)
}

#[tauri::command]
pub fn member_resources_catalog(workspace_id: Option<String>, provider: AgentHarness, local: Option<bool>, local_access: Option<LocalAccess>, state: State<'_, AppState>) -> CommandResult<CatalogView> {
    if provider == AgentHarness::Opencode && local != Some(true) { return Err(DesktopError::unsupported("OpenCode requires a local model")) }
    let root = workspace_id.map(|id| state.with_storage(|s| s.workspace_get(&id)).map_err(storage_error)?
        .map(|record| PathBuf::from(record.canonical_root)).ok_or_else(|| DesktopError::not_ready("Workspace not found"))).transpose()?;
    let catalog = catalog_for(&state, root.as_deref())?.for_provider(catalog_provider(provider));
    let local = local.unwrap_or(false);
    let access = local_access.unwrap_or_default();
    Ok(CatalogView { catalog: if local && access == LocalAccess::Sandbox { catalog.local_only() } else { catalog }, problem: check_harness(&state, provider, local, access).err().map(|error| error.message) })
}

pub fn resolve(state: &AppState, root: &Path, slot: &WorkerSlot) -> CommandResult<Option<ResolvedResources>> {
    resolve_for(state, root, slot.provider, slot.model.as_deref(), slot.resources.as_ref(), LocalAccess::Sandbox)
}

pub fn resolve_for(state: &AppState, root: &Path, provider: Provider, model: Option<&str>, selection: Option<&member_resources::ResourceSelection>, access: LocalAccess) -> CommandResult<Option<ResolvedResources>> {
    let Some(selection) = selection else { return Ok(None) };
    let harness = match provider {
        Provider::Local => model.and_then(thingmaker_supervisor::agents::local::agent_harness),
        Provider::Claude => Some(AgentHarness::Claude),
        Provider::Codex => Some(AgentHarness::Codex),
        Provider::Gemini => None,
    }.ok_or_else(|| DesktopError::unsupported("Select a supported agent harness or restore inherited resources."))?;
    if selection.skills.len() + selection.mcps.len() > 5000 {
        return Err(DesktopError::limit_exceeded("Too many selected resources"));
    }
    check_harness(state, harness, provider == Provider::Local, access)?;
    let catalog = catalog_for(state, Some(root))?.for_provider(catalog_provider(harness));
    let catalog = if provider == Provider::Local && access == LocalAccess::Sandbox { catalog.local_only() } else { catalog };
    let environment = super::session::launch_environment(state).resolve(std::env::vars()).into_iter().collect();
    let resolved = member_resources::resolve(&catalog, selection, &environment)?;
    if resolved.mcps.contains_key(thingmaker_supervisor::delegation::mcp::SERVER_NAME) {
        return Err(DesktopError::conflict("A selected server uses ThingMaker's reserved team-server name"));
    }
    Ok(Some(resolved))
}
