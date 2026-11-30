use crate::{
    commands::{analysis_run::file_analysis_session, file_analysis::ReviewSlot},
    device::{Destination, DeviceError, DeviceState},
    inference::State,
    organization::{
        model,
        run::{self, Graph, Scope},
    },
    persistence::{Error, Store},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    session_id: Uuid,
    scope_id: Uuid,
    listing_generation: Uuid,
}

#[derive(Default)]
pub struct Registry(Mutex<Option<Active>>);

impl Registry {
    pub(crate) fn is_running(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
}

struct Active {
    scope: Uuid,
    listing: Uuid,
    cancelled: Arc<AtomicBool>,
    gate: Arc<crate::organization::verdict::Gate>,
}
struct Lease<'a>(&'a Registry);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().take();
    }
}

fn storage(window: &WebviewWindow) -> Result<Store, &'static str> {
    window
        .state::<Result<Store, Error>>()
        .inner()
        .as_ref()
        .cloned()
        .map_err(|_| "persistenceUnavailable")
}
fn bound(
    window: &WebviewWindow,
    binding: Binding,
    cancelled: Arc<AtomicBool>,
) -> Result<Scope, &'static str> {
    if file_analysis_session(window.clone()).ok() != Some(binding.session_id) {
        return Err("scopeInactive");
    }
    let scope = Scope {
        session: binding.session_id,
        scope: binding.scope_id,
        listing: binding.listing_generation,
        device: window.state::<DeviceState>().inner().clone(),
        inference: window.state::<State>().inner().clone(),
        cancelled,
        gate: Default::default(),
    };
    if !scope.live() {
        return Err("scopeInactive");
    }
    Ok(scope)
}

fn snapshot(scope: &Scope) -> Result<(String, Vec<crate::device::CatalogResource>), &'static str> {
    let files = scope
        .device
        .listing_files(scope.scope, scope.listing)
        .map_err(|_| "scopeInactive")?;
    scope
        .device
        .scoped_selection(scope.scope, scope.listing, &files)
        .map_err(|_| "scopeInactive")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Generate {
    binding: Binding,
    original_images: bool,
    parent: Option<Uuid>,
    base: Option<Uuid>,
    #[serde(default, deserialize_with = "crate::commands::analysis_run::selection")]
    excluded: Vec<Uuid>,
}

#[tauri::command]
pub async fn start_organization_run(
    window: WebviewWindow,
    request: Generate,
) -> Result<Uuid, &'static str> {
    let Generate {
        binding,
        original_images,
        parent,
        base,
        excluded,
    } = request;
    let _device_read = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
    let registry = window.state::<Registry>();
    let cancel = Arc::new(AtomicBool::new(false));
    let scope = Arc::new(bound(&window, binding, cancel.clone())?);
    {
        let mut active = registry.0.lock().unwrap();
        if active.is_some() {
            return Err("busy");
        }
        *active = Some(Active {
            scope: binding.scope_id,
            listing: binding.listing_generation,
            cancelled: cancel,
            gate: scope.gate.clone(),
        });
    }
    let _lease = Lease(&registry);
    let store = storage(&window)?;
    let (label, sources) = snapshot(&scope)?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    let scan = scope
        .device
        .organization_scan(scope.scope, scope.listing)
        .map_err(|_| "scopeInactive")?;
    let exclude = excluded
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    if exclude.len() != excluded.len()
        || exclude
            .iter()
            .any(|id| !sources.iter().any(|s| s.file_id() == *id))
    {
        return Err("unknownFile");
    }
    let mut prepared = run::prepare(&store, &scope, sources, original_images, &exclude).await?;
    let base = match parent {
        Some(parent) => store
            .organization_parent_base(parent, workspace.clone())
            .await
            .map_err(|_| "continuationChanged")?,
        None => base,
    };
    if let Some(base) = base {
        prepared.inherit(&store, &workspace, base).await?;
        if prepared.count() == 0 {
            return Ok(base);
        }
    }
    let graph = Graph::choose(&prepared);
    let (strategy, budget, requests) = graph.consent(prepared.count());
    let manifest = prepared.manifest(&graph, strategy, budget, requests);
    let retries = if let Some(parent) = parent {
        if !store
            .organization_parent(parent, workspace.clone(), manifest.clone())
            .await
            .map_err(|_| "persistenceUnavailable")?
        {
            return Err("continuationChanged");
        }
        store
            .organization_retry_count(parent)
            .await
            .map_err(|_| "persistenceUnavailable")?
    } else {
        0
    };

    let cache_only = if let Some(parent) = parent {
        store
            .organization_reusable_count(parent)
            .await
            .map_err(|_| "persistenceUnavailable")?
            == requests
    } else {
        false
    };
    let _paid = if cache_only {
        None
    } else {
        Some(
            scope
                .inference
                .begin_file_run(scope.session)
                .map_err(|error| error.code)?,
        )
    };
    let credential = if cache_only {
        None
    } else {
        let ledger = serde_json::to_value(
            store
                .usage_summary()
                .await
                .map_err(|_| "persistenceUnavailable")?,
        )
        .map_err(|_| "persistenceUnavailable")?;
        let exposure = ["estimated", "reserved", "inFlight"]
            .into_iter()
            .filter_map(|key| ledger[key].as_i64())
            .sum::<i64>();
        if !scope.live() {
            return Err("cancelled");
        }
        let modal = ReviewSlot::acquire().map_err(|_| "busy")?;
        let (send, receive) = tokio::sync::oneshot::channel();
        let message = format!(
            "Send excerpts of saved semantic summaries for {} files in {label} to Meta Model API (Muse Ember)? {} files are excluded. Summaries may contain identifying information. File contents, paths and filenames are excluded. Previously approved folder names may be sent when extending an approved proposal. Up to {requests} requests, with a new local admission limit of ${:.2}. Current app estimates and holds are ${:.4}. Combined admission threshold: $10. Previously sent tasks without validated results: {retries}. Continuing authorizes new charges for those tasks if needed.",
            prepared.count(),
            prepared.members.len() - prepared.count(),
            budget as f64 / 1e9,
            exposure as f64 / 1e9
        );
        window
            .dialog()
            .message(message)
            .title("Allow organization analysis?")
            .parent(&window)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Generate".into(),
                "Cancel".into(),
            ))
            .show_with_result(move |result| {
                let _modal = modal;
                let choice = matches!(result, MessageDialogResult::Ok)
                    || matches!(result,MessageDialogResult::Custom(ref s) if s=="Generate");
                let _ = send.send(choice);
            });
        let accepted = tokio::select! {
            result=receive=>result.unwrap_or(false),
            _=tokio::time::sleep(std::time::Duration::from_secs(120))=>false,
        };
        if !accepted || !scope.live() {
            return Err("cancelled");
        }
        Some(
            tauri::async_runtime::spawn_blocking(crate::analysis::resolve_file_key)
                .await
                .map_err(|_| "credentialStore")?
                .map_err(|error| error.code)?,
        )
    };
    let id = Uuid::new_v4();
    store
        .begin_organization(
            id,
            workspace,
            scan,
            std::mem::take(&mut prepared.members),
            manifest,
            budget,
            parent,
            base,
        )
        .await
        .map_err(|_| "persistenceUnavailable")?;
    let provider = window.state::<reqwest::Client>().inner().clone();
    let result = run::generate(
        &store,
        scope.clone(),
        id,
        prepared,
        graph,
        &provider,
        credential.as_deref(),
        parent,
    )
    .await;
    if let Err(error) = result {
        let _ = store.finish_organization(id, error).await;
    }
    result
}

#[tauri::command]
pub fn cancel_organization_run(window: WebviewWindow, binding: Binding) -> Result<(), DeviceError> {
    if file_analysis_session(window.clone())? != binding.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    let registry = window.state::<Registry>();
    if let Some(active) = registry.0.lock().unwrap().as_ref().filter(|active| {
        active.scope == binding.scope_id && active.listing == binding.listing_generation
    }) {
        active.cancelled.store(true, Ordering::Release);
    }
    Ok(())
}

#[tauri::command]
pub async fn read_organization_workspace(
    window: WebviewWindow,
    binding: Binding,
    plan: Option<Uuid>,
) -> Result<Option<Value>, &'static str> {
    let scope = bound(&window, binding, Arc::new(AtomicBool::new(false)))?;
    let store = storage(&window)?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    let mut plan = store
        .read_organization(workspace.clone(), plan)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    if let Some(plan) = plan.as_mut() {
        let (_, sources) = snapshot(&scope)?;
        let identities = sources
            .iter()
            .map(|source| (source.object.clone(), source.stamp.clone()))
            .collect();
        let known = store
            .organization_files(workspace, identities)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let ids = sources
            .iter()
            .zip(known)
            .filter_map(|(source, entry)| {
                entry.map(|(file, version)| (file, (version, source.file_id())))
            })
            .collect::<std::collections::HashMap<_, _>>();
        let id = plan["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or("invalidPlan")?;
        let (actions, run, applied) = store
            .organization_execution_overlay(id)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        if let Some(actions) = actions {
            plan["approvedActionCount"] = json!(actions);
        }
        plan["applyRun"] = json!(run);
        if let Some(rows) = plan["rows"].as_array_mut() {
            for row in rows {
                let scope_match = row["file"].as_str().and_then(|id| ids.get(id));
                row["listingFile"] = json!(scope_match.map(|(_, id)| id));
                row["applied"] = json!(row["file"].as_str().is_some_and(|id| applied.contains(id)));
                if !scope_match.is_some_and(|(version, _)| row["version"] == version.as_str()) {
                    row["stale"] = json!(true);
                }
            }
        }
    }
    if !scope.live() {
        return Err("scopeInactive");
    }
    Ok(plan)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Edit {
    plan: Uuid,
    revision: i64,
    file: Uuid,
    folder: Option<String>,
    stem: Option<String>,
    decision: Decision,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Decision {
    Accepted,
    Rejected,
    Pending,
}
impl Decision {
    fn key(&self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Pending => "pending",
        }
    }
}

#[tauri::command]
pub async fn edit_organization_plan(
    window: WebviewWindow,
    binding: Binding,
    edit: Edit,
) -> Result<(), &'static str> {
    if edit.folder.as_ref().is_some_and(|s| s.len() > 36)
        || edit
            .stem
            .as_ref()
            .is_some_and(|s| s.len() > 80 || !model::valid_component(s))
    {
        return Err("invalidName");
    }
    let scope = bound(&window, binding, Arc::new(AtomicBool::new(false)))?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    storage(&window)?
        .edit_organization(
            workspace,
            edit.plan,
            edit.revision,
            edit.file,
            edit.folder,
            edit.stem,
            edit.decision.key(),
            move || scope.live(),
        )
        .await
        .map_err(|_| "revisionConflict")
}

#[tauri::command]
pub async fn check_organization_plan(
    window: WebviewWindow,
    binding: Binding,
    plan: Uuid,
    revision: i64,
    acknowledged: bool,
) -> Result<Uuid, &'static str> {
    let validation = Uuid::new_v4();
    let (store, scope, payload, digest) =
        organization_approval_data(&window, binding, plan, revision, acknowledged, validation)
            .await?;
    store
        .save_organization_check(plan, revision, validation, payload, digest, move || {
            scope.live()
        })
        .await
        .map_err(|_| "revisionConflict")?;
    Ok(validation)
}

#[tauri::command]
pub async fn approve_organization_plan(
    window: WebviewWindow,
    binding: Binding,
    plan: Uuid,
    revision: i64,
    acknowledged: bool,
    validation: Uuid,
) -> Result<(), &'static str> {
    let (store, scope, payload, digest) =
        organization_approval_data(&window, binding, plan, revision, acknowledged, validation)
            .await?;
    store
        .approve_organization(plan, revision, validation, payload, digest, move || {
            scope.live()
        })
        .await
        .map_err(|_| "validationChanged")
}

async fn organization_approval_data(
    window: &WebviewWindow,
    binding: Binding,
    plan: Uuid,
    revision: i64,
    acknowledged: bool,
    validation: Uuid,
) -> Result<(Store, Scope, Value, [u8; 32]), &'static str> {
    let scope = bound(window, binding, Arc::new(AtomicBool::new(false)))?;
    let store = storage(window)?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    let draft = store
        .read_organization(workspace.clone(), Some(plan))
        .await
        .map_err(|_| "persistenceUnavailable")?
        .ok_or("planUnknown")?;
    if draft["revision"] != revision {
        return Err("revisionConflict");
    }
    let rows = draft["rows"].as_array().ok_or("invalidPlan")?;
    if !acknowledged
        && (draft["partial"] == true
            || store
                .organization_scan_partial(plan)
                .await
                .map_err(|_| "persistenceUnavailable")?
            || rows
                .iter()
                .any(|r| r["kind"] == "place" && r["decision"] == "pending"))
    {
        return Err("acknowledgmentRequired");
    }
    let (_, sources) = snapshot(&scope)?;
    let proofs = store
        .organization_proofs(plan)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    let mut current = std::collections::HashMap::new();
    let identities = sources
        .iter()
        .map(|source| (source.object.clone(), source.stamp.clone()))
        .collect();
    let known = store
        .organization_files(workspace.clone(), identities)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    for (source, entry) in sources.into_iter().zip(known) {
        if !scope.live() {
            return Err("scopeInactive");
        }
        if let Some((file, version)) = entry {
            if let Some((wanted, hash)) = proofs.get(&file) {
                if &version != wanted || !run::verify(source.clone(), *hash).await {
                    return Err("resourceChanged");
                }
                current.insert(file, source);
            }
        }
    }
    if current.len() != proofs.len() {
        return Err("resourceChanged");
    }
    let mut operations = Vec::new();
    let mut nodes = std::collections::BTreeMap::new();
    let mut targets = std::collections::HashSet::new();
    let folders = draft["folders"].as_array().ok_or("invalidPlan")?;
    for row in rows.iter().filter(|r| r["decision"] == "accepted") {
        let file = row["file"].as_str().ok_or("invalidPlan")?;
        let source = current.get(file).ok_or("resourceChanged")?;
        let name = match row["stem"].as_str().filter(|_| row["useStem"] == true) {
            Some(stem) if source.extension().is_empty() => stem.to_owned(),
            Some(stem) => format!("{stem}.{}", source.extension()),
            None => source.exact_name().ok_or("invalidName")?,
        };
        let parts = folder_path(folders, row["folder"].as_str())?;
        let same_parent = parts
            .iter()
            .map(|part| part.segment)
            .eq(source.relative_parents().iter().map(String::as_str));
        if same_parent && source.exact_name().as_deref() == Some(&name) {
            continue;
        }
        if same_parent
            && source
                .exact_name()
                .is_some_and(|original| model::name_key(&original) == model::name_key(&name))
        {
            return Err("caseOnlyRename");
        }
        let mut path = parts.iter().map(|part| part.segment).collect::<Vec<_>>();
        if !model::valid_component(&name)
            || path.iter().map(|segment| segment.len() + 1).sum::<usize>() + name.len() > 240
        {
            return Err("invalidName");
        }
        for (position, node) in parts.iter().enumerate() {
            if nodes.contains_key(&(position, node.id)) {
                continue;
            }
            let observed = source
                .probe_destination(&path[..=position])
                .map_err(|_| "destinationUnverified")?;
            let expected = if node.kind == "existing" {
                let proof = store
                    .organization_folder_identity(plan, node.id.into())
                    .await
                    .map_err(|_| "persistenceUnavailable")?
                    .ok_or("invalidPlan")?;
                if observed != Destination::Directory(proof.clone()) {
                    return Err("destinationConflict");
                }
                json!({"kind":"existing","identity":proof})
            } else {
                if observed != Destination::Missing {
                    return Err("destinationConflict");
                }
                json!({"kind":"missing"})
            };
            nodes.insert((position,node.id),json!({"folderId":node.id,"parentId":node.parent,"segment":node.segment,"kind":node.kind,"expectedDirectory":expected}));
        }
        path.push(&name);
        let absent = if path.len() == 1 {
            source.destination_absent(&name)
        } else {
            source
                .probe_destination(&path)
                .map(|value| value == Destination::Missing)
        };
        if !absent.map_err(|_| "destinationUnverified")? {
            return Err("destinationConflict");
        }
        if !targets.insert((row["folder"].as_str(), model::name_key(&name))) {
            return Err("destinationConflict");
        }
        operations.push(json!({"fileId":file,"versionId":row["version"],"sourceSha256":hex(proofs[file].1),"destinationFolderId":row["folder"],"targetName":name,"expectTargetMissing":true}));
    }
    for node in nodes.values() {
        let key = (
            node["parentId"].as_str(),
            model::name_key(node["segment"].as_str().ok_or("invalidPlan")?),
        );
        if targets.contains(&key) {
            return Err("destinationConflict");
        }
    }
    operations.sort_by(|a, b| a["fileId"].as_str().cmp(&b["fileId"].as_str()));
    let scan = store
        .organization_plan_scan(plan)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    let payload = json!({"version":1,"workspaceId":workspace,"scanId":scan,"planId":plan,"editRevision":revision,"validationSchema":1,
        "validationId":validation,"folders":nodes.into_values().collect::<Vec<_>>(),"operations":operations});
    let typed: crate::organization::plan::ApprovedOrganizationPlanV1 =
        serde_json::from_value(payload).map_err(|_| "invalidPlan")?;
    let (canonical, digest) = typed.canonical().map_err(|_| "invalidPlan")?;
    crate::execution::plan::decode(&canonical.to_string(), &digest).map_err(|_| "invalidPlan")?;
    Ok((store, scope, canonical, digest))
}
fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(s, "{byte:02x}");
    }
    s
}

#[tauri::command]
pub fn organization_run_updates(
    window: WebviewWindow,
    binding: Binding,
) -> Result<Option<crate::organization::verdict::Candidate>, &'static str> {
    bound(&window, binding, Default::default())?;
    let registry = window.state::<Registry>();
    let active = registry.0.lock().unwrap();
    Ok(active
        .as_ref()
        .filter(|active| {
            active.scope == binding.scope_id
                && active.listing == binding.listing_generation
                && !active.cancelled.load(Ordering::Acquire)
        })
        .and_then(|active| active.gate.candidate()))
}

#[tauri::command]
pub fn validate_organization_results(
    window: WebviewWindow,
    binding: Binding,
    receipt: Uuid,
    accepted: bool,
) -> Result<bool, &'static str> {
    bound(&window, binding, Default::default())?;
    let registry = window.state::<Registry>();
    let active = registry.0.lock().unwrap();
    Ok(active
        .as_ref()
        .filter(|active| {
            active.scope == binding.scope_id
                && active.listing == binding.listing_generation
                && !active.cancelled.load(Ordering::Acquire)
        })
        .is_some_and(|active| active.gate.verdict(receipt, accepted)))
}

struct FolderPart<'a> {
    id: &'a str,
    parent: Option<&'a str>,
    segment: &'a str,
    kind: &'a str,
}

fn folder_path<'a>(
    folders: &'a [Value],
    mut parent: Option<&'a str>,
) -> Result<Vec<FolderPart<'a>>, &'static str> {
    let mut path = Vec::new();
    while let Some(id) = parent {
        if path.len() >= 3 {
            return Err("invalidPlan");
        }
        let node = folders
            .iter()
            .find(|folder| folder["id"] == id)
            .ok_or("invalidPlan")?;
        let segment = node["name"]
            .as_str()
            .filter(|s| model::destination_folder_name(s))
            .ok_or("invalidName")?;
        parent = node["parent"].as_str();
        path.push(FolderPart {
            id,
            parent,
            segment,
            kind: node["kind"].as_str().ok_or("invalidPlan")?,
        });
    }
    path.reverse();
    Ok(path)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewFolder {
    plan: Uuid,
    revision: i64,
    parent: Option<String>,
    name: String,
    existing: bool,
}

#[tauri::command]
pub async fn add_organization_folder(
    window: WebviewWindow,
    binding: Binding,
    folder: NewFolder,
) -> Result<(), &'static str> {
    if !model::destination_folder_name(&folder.name) {
        return Err("invalidName");
    }
    let scope = bound(&window, binding, Default::default())?;
    let store = storage(&window)?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    let draft = store
        .read_organization(workspace.clone(), Some(folder.plan))
        .await
        .map_err(|_| "persistenceUnavailable")?
        .ok_or("planUnknown")?;
    if draft["revision"] != folder.revision || draft["approved"] == true {
        return Err("revisionConflict");
    }
    let folders = draft["folders"].as_array().ok_or("invalidPlan")?;
    let parts = folder_path(folders, folder.parent.as_deref())?;
    if parts.len() >= 3 {
        return Err("invalidName");
    }
    let mut path = parts.iter().map(|part| part.segment).collect::<Vec<_>>();
    path.push(&folder.name);
    let (_, sources) = snapshot(&scope)?;
    let source = sources.first().ok_or("scopeInactive")?;
    let identity = match (
        folder.existing,
        source
            .probe_destination(&path)
            .map_err(|_| "destinationUnverified")?,
    ) {
        (false, Destination::Missing) => None,
        (true, Destination::Directory(id)) => Some(id),
        _ => return Err("destinationConflict"),
    };
    store
        .add_organization_folder(
            workspace,
            folder.plan,
            folder.revision,
            folder.parent,
            folder.name,
            identity,
            move || scope.live(),
        )
        .await
        .map_err(|_| "revisionConflict")
}

#[tauri::command]
pub async fn accept_organization_moves(
    window: WebviewWindow,
    binding: Binding,
    plan: Uuid,
    revision: i64,
) -> Result<(), &'static str> {
    let scope = bound(&window, binding, Default::default())?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    storage(&window)?
        .accept_organization_moves(workspace, plan, revision, move || scope.live())
        .await
        .map_err(|_| "revisionConflict")
}

#[tauri::command]
pub(crate) async fn bind_organization_current_folder(
    window: WebviewWindow,
    binding: Binding,
    plan_id: Uuid,
    edit_revision: i64,
    listing_file_id: Uuid,
) -> Result<Value, &'static str> {
    let scope = bound(&window, binding, Default::default())?;
    let (workspace, source) = {
        let (_, files) = scope
            .device
            .scoped_selection(scope.scope, scope.listing, &[listing_file_id])
            .map_err(|_| "scopeInactive")?;
        let file = files.into_iter().next().ok_or("resourceChanged")?;
        (file.workspace.clone(), file)
    };
    let names = source
        .relative_parents()
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Err("invalidPlan");
    }
    let before = source
        .folder_proofs(&names)
        .map_err(|_| "resourceChanged")?;
    let mut parts = Vec::new();
    for end in 1..=names.len() {
        let Destination::Directory(identity) = source
            .probe_destination(&names[..end])
            .map_err(|_| "resourceChanged")?
        else {
            return Err("resourceChanged");
        };
        parts.push((names[end - 1].to_owned(), identity));
    }
    if source
        .folder_proofs(&names)
        .map_err(|_| "resourceChanged")?
        != before
        || before.as_slice() != source.relative_parent_proofs().as_slice()
    {
        return Err("resourceChanged");
    }
    let id = storage(&window)?
        .bind_current_folder(workspace, plan_id, edit_revision, parts, move || {
            scope.live()
        })
        .await
        .map_err(|_| "revisionConflict")?;
    Ok(json!({"folderId":id,"editRevision":edit_revision+1}))
}
