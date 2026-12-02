use crate::{
    commands::analysis_run::file_analysis_session,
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
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    session_id: Uuid,
    scope_id: Uuid,
    listing_generation: Uuid,
}

#[derive(Default)]
pub struct Registry(Mutex<Option<Active>>, Mutex<Option<(Binding, Uuid)>>);

impl Registry {
    pub(crate) fn is_running(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
}

struct Active {
    scope: Uuid,
    listing: Uuid,
    request: Option<Uuid>,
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
    request_id: Option<Uuid>,
    original_images: bool,
    parent: Option<Uuid>,
    base: Option<Uuid>,
    #[serde(default, deserialize_with = "crate::commands::analysis_run::selection")]
    selected: Vec<Uuid>,
    #[serde(default)]
    retry_possible: bool,
}

#[tauri::command]
pub async fn start_organization_run(
    window: WebviewWindow,
    request: Generate,
) -> Result<Uuid, &'static str> {
    let Generate {
        binding,
        request_id,
        original_images,
        parent,
        base,
        selected,
        retry_possible,
    } = request;
    let _device_read = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
    let registry = window.state::<Registry>();
    let cancel = Arc::new(AtomicBool::new(false));
    let scope = Arc::new(bound(&window, binding, cancel.clone())?);
    {
        let _slot = super::file_analysis::ReviewSlot::acquire().map_err(|_| "busy")?;
        let mut active = registry.0.lock().unwrap();
        let mut pending = registry.1.lock().unwrap();
        if request_id.is_some_and(|id| *pending == Some((binding, id))) {
            pending.take();
            return Err("cancelled");
        }
        if active.is_some() {
            return Err("busy");
        }
        *active = Some(Active {
            scope: binding.scope_id,
            listing: binding.listing_generation,
            request: request_id,
            cancelled: cancel,
            gate: scope.gate.clone(),
        });
    }
    let _lease = Lease(&registry);
    let store = storage(&window)?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    let scan = scope
        .device
        .organization_scan(scope.scope, scope.listing)
        .map_err(|_| "scopeInactive")?;
    let (sources, mut excluded) = if let Some(parent) = parent {
        if !selected.is_empty() {
            return Err("continuationChanged");
        }
        let (_, sources) = snapshot(&scope)?;
        let ids = sources
            .iter()
            .map(|source| (source.object.clone(), source.stamp.clone()))
            .collect();
        let current = store
            .organization_files(workspace.clone(), ids)
            .await
            .map_err(|_| "persistenceUnavailable")?;
        let members = store
            .organization_parent_members(parent, workspace.clone())
            .await
            .map_err(|_| "continuationChanged")?;
        let mut exclude = std::collections::HashSet::new();
        let mut matched = Vec::new();
        for (source, identity) in sources.into_iter().zip(current) {
            let Some((file, version)) = identity else {
                continue;
            };
            if let Some((expected, hold)) = members.get(&file) {
                if expected != &version {
                    return Err("continuationChanged");
                }
                if hold.as_deref() == Some("userExcluded") {
                    exclude.insert(source.file_id());
                }
                matched.push(source);
            }
        }
        if matched.len() != members.len() || matched.is_empty() {
            return Err("continuationChanged");
        }
        (matched, exclude)
    } else {
        if selected.is_empty() {
            return Err("analysisUnavailable");
        }
        let (_, sources) = scope
            .device
            .scoped_selection(scope.scope, scope.listing, &selected)
            .map_err(|_| "unknownFile")?;
        (sources, std::collections::HashSet::new())
    };
    let exclusions = store
        .exclusions(workspace.clone())
        .await
        .map_err(|_| "persistenceUnavailable")?;
    excluded.extend(
        sources
            .iter()
            .filter(|source| {
                exclusions.blocks_analysis(source)
                    || exclusions.proposal_files.contains(&source.object)
            })
            .map(|source| source.file_id()),
    );
    let mut prepared = run::prepare(&store, &scope, sources, original_images, &excluded).await?;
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
    prepared.add_context(
        scope
            .device
            .organization_directories(scope.scope, scope.listing)
            .map_err(|_| "scopeInactive")?
            .into_iter()
            .filter(|(_, proofs)| {
                !proofs
                    .iter()
                    .any(|proof| exclusions.folders.contains(proof))
            })
            .collect(),
    );
    let graph = Graph::choose(&prepared);
    let (strategy, budget, requests) = graph.consent(prepared.count());
    let manifest = prepared.manifest(&graph, strategy, budget, requests);
    if let Some(parent) = parent {
        if !store
            .organization_parent(parent, workspace.clone(), manifest.clone())
            .await
            .map_err(|_| "persistenceUnavailable")?
        {
            return Err("continuationChanged");
        }
    }
    let cache_only = if let Some(parent) = parent {
        store
            .organization_reusable_count(parent)
            .await
            .map_err(|_| "persistenceUnavailable")?
            == if matches!(graph, Graph::Direct) {
                1
            } else {
                requests
            }
    } else {
        false
    };
    if let Some(parent) = parent {
        if !cache_only
            && !retry_possible
            && store
                .organization_has_possible_sends(parent)
                .await
                .map_err(|_| "persistenceUnavailable")?
        {
            return Err("retryDisclosureRequired");
        }
    }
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
        if !scope.live() {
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
pub fn cancel_organization_run(
    window: WebviewWindow,
    binding: Binding,
    request_id: Option<Uuid>,
) -> Result<(), DeviceError> {
    if file_analysis_session(window.clone())? != binding.session_id {
        return Err(DeviceError::ScopeInactive);
    }
    let registry = window.state::<Registry>();
    let active = registry.0.lock().unwrap();
    if let Some(active) = active.as_ref().filter(|active| {
        active.scope == binding.scope_id
            && active.listing == binding.listing_generation
            && request_id.is_none_or(|id| active.request == Some(id))
    }) {
        active.cancelled.store(true, Ordering::Release);
    } else if let Some(id) = request_id {
        *registry.1.lock().unwrap() = Some((binding, id));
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
    let current_id = store
        .current_organization_id(workspace.clone())
        .await
        .map_err(|_| "persistenceUnavailable")?;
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
            .filter_map(|(source, entry)| entry.map(|(file, version)| (file, (version, source))))
            .collect::<std::collections::HashMap<_, _>>();
        let id = plan["id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or("invalidPlan")?;
        plan["current"] = json!(current_id.as_deref() == Some(&id.to_string()));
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
                row["listingFile"] = json!(scope_match.map(|(_, source)| source.file_id()));
                if let Some((_, source)) = scope_match {
                    row["sourceName"] = json!(source.exact_name());
                    row["sourceExtension"] = json!(source.extension());
                    row["sourceParents"] = json!(source.relative_parents());
                    row["effectiveName"] = json!(effective_organization_name(row, source));
                }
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Repair {
    plan: Uuid,
    revision: i64,
    #[serde(deserialize_with = "crate::commands::analysis_run::selection")]
    excluded: Vec<Uuid>,
}

#[tauri::command]
pub async fn repair_organization_plan(
    window: WebviewWindow,
    binding: Binding,
    repair: Repair,
) -> Result<(), &'static str> {
    let _edit_lease = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
    let scope = bound(&window, binding, Arc::new(AtomicBool::new(false)))?;
    let workspace = scope
        .device
        .catalog_workspace(&scope.scope.to_string())
        .map_err(|_| "scopeInactive")?;
    storage(&window)?
        .repair_organization(
            workspace,
            repair.plan,
            repair.revision,
            repair.excluded,
            move || scope.live(),
        )
        .await
        .map_err(|_| "revisionConflict")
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
    let _edit_lease = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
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

fn effective_organization_name(
    row: &Value,
    source: &crate::device::CatalogResource,
) -> Option<String> {
    match row["stem"].as_str().filter(|_| row["useStem"] == true) {
        Some(stem) if source.extension().is_empty() => Some(stem.to_owned()),
        Some(stem) => Some(format!("{stem}.{}", source.extension())),
        None => source.exact_name(),
    }
}

pub(super) async fn organization_approval_data(
    store: &Store,
    lease: &crate::device::mutation::Lease,
    plan: Uuid,
    revision: i64,
    validation: Uuid,
    cancelled: &AtomicBool,
    issues: &mut Vec<super::execution::Issue>,
) -> Result<(Value, [u8; 32]), &'static str> {
    let workspace = lease.workspace.clone();
    let draft = store
        .read_organization(workspace.clone(), None)
        .await
        .map_err(|_| "persistenceUnavailable")?
        .ok_or("planUnknown")?;
    if draft["id"].as_str() != Some(&plan.to_string()) || draft["revision"] != revision {
        return Err("revisionConflict");
    }
    let rows = draft["rows"].as_array().ok_or("invalidPlan")?;
    let sources = lease.catalog_sources().map_err(|_| "scopeInactive")?;
    let exclusions = store
        .exclusions(workspace.clone())
        .await
        .map_err(|_| "persistenceUnavailable")?;
    let proofs = store
        .organization_proofs(plan)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    let mut changed = std::collections::HashMap::new();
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
        if !lease.live() || cancelled.load(Ordering::Acquire) {
            return Err("scopeInactive");
        }
        if let Some((file, version)) = entry {
            if let Some((wanted, hash)) = proofs.get(&file) {
                if exclusions.blocks_analysis(&source)
                    || exclusions.proposal_files.contains(&source.object)
                {
                    changed.insert(file, "excludedFromWorkflow");
                    continue;
                }
                let mut path = source.relative_parents().to_vec();
                if let Some(name) = source.exact_name() {
                    path.push(name);
                } else {
                    changed.insert(file, "sourceChanged");
                    continue;
                }
                match lease.observe_bound(
                    &path.join("/"),
                    source.relative_parent_proofs(),
                    cancelled,
                ) {
                    Ok(Some(observed))
                        if &version == wanted
                            && observed.object == source.object
                            && observed.stamp == source.stamp
                            && observed.digest == *hash =>
                    {
                        current.insert(file, source);
                    }
                    Ok(None) => {
                        changed.insert(file, "sourceMissing");
                    }
                    Err(DeviceError::Cancelled) => return Err("cancelled"),
                    _ => {
                        changed.insert(file, "sourceChanged");
                    }
                }
            }
        }
    }
    let mut operations = Vec::new();
    let mut nodes = std::collections::BTreeMap::new();
    let mut targets = std::collections::HashMap::new();
    let mut internal_conflicts = std::collections::BTreeSet::new();
    let folders = draft["folders"].as_array().ok_or("invalidPlan")?;
    for row in rows.iter().filter(|r| r["decision"] == "accepted") {
        let file = row["file"].as_str().ok_or("invalidPlan")?;
        let outcome = async {
        let source = current.get(file).ok_or_else(|| changed.get(file).copied().unwrap_or("sourceMissing"))?;
        let name = effective_organization_name(row, source).ok_or("invalidName")?;
        let parts = folder_path(folders, row["folder"].as_str())?;
        let same_parent = parts
            .iter()
            .map(|part| part.segment)
            .eq(source.relative_parents().iter().map(String::as_str));
        if same_parent && source.exact_name().as_deref() == Some(&name) {
            return Ok(());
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
            if matches!(&observed, Destination::Directory(proof) if exclusions.folders.contains(proof)) {
            return Err("excludedFromWorkflow");
        }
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
        if let Some(other) = targets.insert((row["folder"].as_str(), model::name_key(&name)), file) {
            internal_conflicts.extend([other, file]);
        }
        operations.push(json!({"fileId":file,"versionId":row["version"],"sourceSha256":hex(proofs[file].1),"destinationFolderId":row["folder"],"targetName":name,"expectTargetMissing":true}));
        Ok::<(), &'static str>(())
        }.await;
        if let Err(reason) = outcome {
            issues.push(super::execution::Issue {
                file: file.to_owned(),
                reason,
            });
        }
    }
    for node in nodes.values() {
        let key = (
            node["parentId"].as_str(),
            model::name_key(node["segment"].as_str().ok_or("invalidPlan")?),
        );
        if let Some(file) = targets.get(&key) {
            internal_conflicts.insert(*file);
            let folder_id = node["folderId"].as_str();
            for operation in &operations {
                if folder_path(folders, operation["destinationFolderId"].as_str())?
                    .iter()
                    .any(|part| Some(part.id) == folder_id)
                {
                    internal_conflicts.insert(operation["fileId"].as_str().ok_or("invalidPlan")?);
                }
            }
        }
    }
    let already_reported = issues
        .iter()
        .map(|issue| issue.file.clone())
        .collect::<std::collections::HashSet<_>>();
    issues.extend(
        internal_conflicts
            .into_iter()
            .filter(|file| !already_reported.contains(*file))
            .map(|file| super::execution::Issue {
                file: file.to_owned(),
                reason: "destinationConflict",
            }),
    );
    if !issues.is_empty() {
        return Err("validationFailed");
    }
    operations.sort_by(|a, b| a["fileId"].as_str().cmp(&b["fileId"].as_str()));
    let scan = store
        .organization_plan_scan(plan)
        .await
        .map_err(|_| "persistenceUnavailable")?;
    let payload = json!({"version":2,"workspaceId":workspace,"scanId":scan,"planId":plan,"editRevision":revision,"validationSchema":1,
        "validationId":validation,"folders":nodes.into_values().collect::<Vec<_>>(),"operations":operations});
    let typed: crate::organization::plan::ApprovedOrganizationPlanV1 =
        serde_json::from_value(payload).map_err(|_| "invalidPlan")?;
    let (canonical, digest) = typed.canonical().map_err(|_| "invalidPlan")?;
    crate::execution::plan::decode(&canonical.to_string(), &digest).map_err(|_| "invalidPlan")?;
    Ok((canonical, digest))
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
    cursor: usize,
) -> Result<crate::organization::verdict::Updates, &'static str> {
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
        .map(|active| active.gate.updates(cursor))
        .unwrap_or_default())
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
        if path.len() >= 16 {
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
    let _edit_lease = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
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
    if parts.len() >= 16 {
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
    let _edit_lease = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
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
    let _edit_lease = window
        .state::<DeviceState>()
        .mutation_read_lease()
        .map_err(|_| "busy")?;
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
