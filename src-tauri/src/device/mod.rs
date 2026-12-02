use serde::Serialize;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub mod analysis;
mod archive;
#[cfg(test)]
pub(crate) use archive::fixture as archive_fixture;
mod discovery;
mod preparation;
mod preview;
mod read;
pub(crate) mod resources;
pub(crate) mod search;
#[cfg(target_os = "macos")]
mod video_frame;
pub(crate) mod watch;
pub use read::ReadMode;
pub const MAX_READ_BYTES: usize = read::MAX_BYTES;
use discovery::Resource;
pub use discovery::{Discovery, DiscoveryBatch, ListingPage};
#[cfg(target_os = "macos")]
use macos::Identity;
#[cfg(target_os = "macos")]
use macos::catalog_keys;
#[cfg(windows)]
use windows::Identity;
#[cfg(windows)]
use windows::catalog_keys;
#[cfg(not(any(target_os = "macos", windows)))]
fn catalog_keys(_: Identity) -> (Vec<u8>, Vec<u8>) {
    (Vec::new(), Vec::new())
}

#[cfg(not(any(target_os = "macos", windows)))]
type Identity = ();
use uuid::Uuid;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Root;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Root;

#[cfg(not(any(target_os = "macos", windows)))]
struct Root;

#[cfg(not(any(target_os = "macos", windows)))]
impl Root {
    fn persistent_key(&self) -> Result<Vec<u8>, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn open(_: &std::path::Path) -> Result<Self, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn hidden(&self) -> Result<bool, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn file_hidden(&self, _: &std::ffi::OsStr) -> Result<bool, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn visit(
        &self,
        _: &mut impl FnMut() -> bool,
        _: &mut impl FnMut(discovery::Entry) -> bool,
    ) -> Result<(), DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn open_file(&self, _: &Resource) -> Result<(std::fs::File, u64), DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn verify_file(&self, _: &std::fs::File, _: &Resource) -> Result<u64, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceError {
    InvalidRequest,
    ScopeInactive,
    UnsupportedResource,
    PermissionDenied,
    Busy,
    Cancelled,
    Unavailable,
    UnknownFile,
    ResourceChanged,
    ExcludedResource,
    SourceAccessRequired,
    TargetOccupied,
    LimitExceeded,
    DecodeFailed,
    PdfEncrypted,
}

impl DeviceError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalidRequest",
            Self::ScopeInactive => "scopeInactive",
            Self::UnsupportedResource => "unsupportedResource",
            Self::PermissionDenied => "permissionDenied",
            Self::Busy => "busy",
            Self::Cancelled => "cancelled",
            Self::Unavailable => "unavailable",
            Self::UnknownFile => "unknownFile",
            Self::ResourceChanged => "resourceChanged",
            Self::ExcludedResource => "excludedResource",
            Self::SourceAccessRequired => "sourceAccessRequired",
            Self::TargetOccupied => "targetOccupied",
            Self::LimitExceeded => "limitExceeded",
            Self::DecodeFailed => "decodeFailed",
            Self::PdfEncrypted => "pdfEncrypted",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    scope_id: Uuid,
    label: String,
    capabilities: [&'static str; 2],
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Selection {
    Selected { scope: Scope },
    Cancelled,
}

struct Grant {
    scope: Scope,
    root: Arc<Root>,
    selected_path: std::path::PathBuf,
    picked_files: Option<Arc<Vec<Resource>>>,
    resources: Arc<HashMap<Uuid, Resource>>,
    listing: Option<(
        Uuid,
        Vec<discovery::FileMetadata>,
        Vec<discovery::DirectoryMetadata>,
    )>,
    workspace: Option<String>,
    discovery_scan: Option<i64>,
    catalog_cancelled: Arc<AtomicBool>,
    scope_cancelled: Arc<AtomicBool>,
    last_request: u32,
    cancelled_next: bool,
}

impl Drop for Grant {
    fn drop(&mut self) {
        self.catalog_cancelled.store(true, Ordering::Release);
        self.scope_cancelled.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
struct Operation {
    discovering: bool,
    scope: Uuid,
    request: u32,
    cancelled: Arc<AtomicBool>,
}

pub struct Work {
    operation: Operation,
    root: Arc<Root>,
    resource: Option<Resource>,
    picked_files: Option<Arc<Vec<Resource>>>,
}

fn parse_scope(id: &str) -> Result<Uuid, DeviceError> {
    if id.len() != 36 {
        return Err(DeviceError::InvalidRequest);
    }
    Uuid::parse_str(id).map_err(|_| DeviceError::InvalidRequest)
}

fn display_label(name: &std::ffi::OsStr, fallback: &str) -> String {
    let label: String = name
        .to_string_lossy()
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(255)
        .collect();
    if label.is_empty() {
        fallback.to_owned()
    } else {
        label
    }
}

#[derive(Default)]
struct Session {
    ready: bool,
    picker: Option<Uuid>,
    accept_picker: bool,
    active: Option<Grant>,
    operation: Option<Operation>,
    mutation: Option<Uuid>,
    mutation_readers: usize,
}

#[derive(Clone, Default)]
pub struct DeviceState(Arc<Mutex<Session>>);

#[derive(Clone)]
pub(crate) struct CatalogResource {
    pub workspace: String,
    pub object: Vec<u8>,
    pub stamp: Vec<u8>,
    root: Arc<Root>,
    resource: Resource,
    pub cancelled: Arc<AtomicBool>,
}

impl CatalogResource {
    pub(crate) fn digest_budget(&self) -> u64 {
        let limit = read::analysis_digest_limit(&self.resource.name) as u64;
        self.resource.size.unwrap_or(limit).min(limit)
    }

    pub(crate) fn digest(&self) -> Result<[u8; 32], DeviceError> {
        discovery::check_file(&self.root, &self.resource)?;
        read::analysis_content_digest(
            &self.root,
            &self.resource,
            &self.cancelled,
            std::time::Instant::now(),
        )
    }
}

fn owns_operation(session: &Session, work: &Operation) -> bool {
    session
        .operation
        .as_ref()
        .is_some_and(|operation| Arc::ptr_eq(&operation.cancelled, &work.cancelled))
}

impl DeviceState {
    pub(crate) fn owns_scope(&self, id: &str) -> bool {
        parse_scope(id).is_ok_and(|id| {
            self.0
                .lock()
                .unwrap()
                .active
                .as_ref()
                .is_some_and(|grant| grant.scope.scope_id == id)
        })
    }

    pub(crate) fn reset_library_scope(&self) -> Result<(), DeviceError> {
        let mut session = self.0.lock().unwrap();
        if session.operation.is_some() || session.picker.is_some() {
            return Err(DeviceError::Busy);
        }
        session.active = None;
        Ok(())
    }

    pub(crate) fn library_registration(
        &self,
        id: Uuid,
    ) -> Result<crate::persistence::library::SourceRegistration, DeviceError> {
        let session = self.0.lock().unwrap();
        let grant = session
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == id)
            .ok_or(DeviceError::ScopeInactive)?;
        let workspace = grant.workspace.clone().ok_or(DeviceError::ScopeInactive)?;
        let locator = grant
            .selected_path
            .to_str()
            .ok_or(DeviceError::UnsupportedResource)?;
        let items = if let Some(files) = &grant.picked_files {
            files
                .iter()
                .map(|file| {
                    Ok((
                        catalog_keys(file.identity).0,
                        display_label(&file.name, "Selected file"),
                        Some(
                            file.name
                                .to_str()
                                .ok_or(DeviceError::UnsupportedResource)?
                                .to_owned(),
                        ),
                    ))
                })
                .collect::<Result<_, DeviceError>>()?
        } else {
            vec![(Vec::new(), grant.scope.label.clone(), None)]
        };
        Ok(crate::persistence::library::SourceRegistration {
            workspace,
            locator: locator.to_owned(),
            items,
        })
    }

    pub(crate) fn library_watch_path(
        saved: &crate::persistence::library::Reopen,
    ) -> Result<(std::path::PathBuf, bool), DeviceError> {
        let path = std::path::PathBuf::from(&saved.locator);
        let root = Root::open(&path)?;
        if root.persistent_key()? != saved.root {
            return Err(DeviceError::ResourceChanged);
        }
        if saved.object.is_empty() {
            return Ok((path, true));
        }
        let name = saved
            .leaf
            .as_deref()
            .filter(|name| crate::organization::model::valid_component(name))
            .ok_or(DeviceError::UnknownFile)?;
        let resource = root
            .mutation_resource(name)?
            .ok_or(DeviceError::UnknownFile)?;
        if catalog_keys(resource.identity).0 != saved.object {
            return Err(DeviceError::ResourceChanged);
        }
        Ok((path.join(name), false))
    }

    pub(crate) fn reopen_library(
        &self,
        saved: crate::persistence::library::Reopen,
    ) -> Result<Selection, DeviceError> {
        if !saved.object.is_empty() {
            return self.reopen_library_file(crate::persistence::library::FileLocator {
                source: saved,
                parents: Vec::new(),
                proofs: Vec::new(),
            });
        }
        let path = std::path::PathBuf::from(&saved.locator);
        let ticket = self.begin_picker()?;
        let result = self.finish_matching_picker(ticket, Some(path), Some(&saved.root));
        if result.is_err() {
            self.abandon_picker(ticket);
        }
        result
    }

    pub(crate) fn reopen_library_file(
        &self,
        tracked: crate::persistence::library::FileLocator,
    ) -> Result<Selection, DeviceError> {
        let ticket = self.begin_picker()?;
        let expected = tracked.source.root.clone();
        let result = self.finish_scope_picker(
            ticket,
            Some(std::path::PathBuf::from(&tracked.source.locator)),
            Some(&expected),
            None,
            Some(tracked),
        );
        if result.is_err() {
            self.abandon_picker(ticket);
        }
        result
    }

    fn cancel_active(session: &mut Session) {
        if let Some(operation) = session.operation.take() {
            operation.cancelled.store(true, Ordering::Release);
        }
    }

    pub fn page_loading(&self) {
        let mut session = self.0.lock().unwrap();
        session.ready = false;
        session.accept_picker = false;
        Self::cancel_active(&mut session);
        session.active = None;
    }

    pub fn page_ready(&self) {
        self.0.lock().unwrap().ready = true;
    }

    pub fn begin_picker(&self) -> Result<Uuid, DeviceError> {
        let mut session = self.0.lock().unwrap();
        if !session.ready {
            return Err(DeviceError::ScopeInactive);
        }
        if session.picker.is_some() || session.mutation.is_some() {
            return Err(DeviceError::Busy);
        }
        let ticket = Uuid::new_v4();
        session.picker = Some(ticket);
        session.accept_picker = true;
        Ok(ticket)
    }

    #[cfg(test)]
    pub fn finish_picker(
        &self,
        ticket: Uuid,
        path: Option<std::path::PathBuf>,
    ) -> Result<Selection, DeviceError> {
        self.finish_matching_picker(ticket, path, None)
    }

    pub(crate) fn finish_matching_picker(
        &self,
        ticket: Uuid,
        path: Option<std::path::PathBuf>,
        expected: Option<&[u8]>,
    ) -> Result<Selection, DeviceError> {
        self.finish_scope_picker(ticket, path, expected, None, None)
    }

    pub(crate) fn finish_files_picker(
        &self,
        ticket: Uuid,
        paths: Option<Vec<std::path::PathBuf>>,
    ) -> Result<Selection, DeviceError> {
        let Some(paths) = paths else {
            return self.finish_matching_picker(ticket, None, None);
        };
        let parent = paths
            .first()
            .and_then(|path| path.parent())
            .ok_or(DeviceError::InvalidRequest)?;
        if paths.iter().any(|path| path.parent() != Some(parent)) {
            return Err(DeviceError::InvalidRequest);
        }
        self.finish_scope_picker(ticket, Some(parent.to_owned()), None, Some(paths), None)
    }

    fn finish_scope_picker(
        &self,
        ticket: Uuid,
        path: Option<std::path::PathBuf>,
        expected: Option<&[u8]>,
        files: Option<Vec<std::path::PathBuf>>,
        tracked: Option<crate::persistence::library::FileLocator>,
    ) -> Result<Selection, DeviceError> {
        {
            let mut session = self.0.lock().unwrap();
            if session.picker != Some(ticket) {
                return Err(DeviceError::Cancelled);
            }
            if !session.accept_picker {
                session.picker = None;
                return Err(DeviceError::Cancelled);
            }
        }
        let opened = path.map(|path| {
            let root = Root::open(&path).map_err(|error| match error {
                DeviceError::Unavailable
                | DeviceError::PermissionDenied
                | DeviceError::UnsupportedResource
                    if tracked.is_some() =>
                {
                    DeviceError::SourceAccessRequired
                }
                other => other,
            })?;
            if let Some(expected) = expected
                && root.persistent_key()? != expected
            {
                return Err(DeviceError::ScopeInactive);
            }
            if discovery::dot_path(&path) || (expected.is_none() && root.hidden()?) {
                return Err(DeviceError::ExcludedResource);
            }
            let picked_files = if let Some(tracked) = tracked {
                let leaf = tracked
                    .source
                    .leaf
                    .as_deref()
                    .ok_or(DeviceError::UnknownFile)?;
                let parent = discovery::eligible_parent(
                    &root,
                    &tracked.parents,
                    &tracked.proofs,
                    leaf.as_ref(),
                )?;
                let mut resource = parent
                    .as_ref()
                    .unwrap_or(&root)
                    .mutation_resource(leaf)?
                    .ok_or(DeviceError::UnknownFile)?;
                if catalog_keys(resource.identity).0 != tracked.source.object {
                    return Err(DeviceError::ResourceChanged);
                }
                resource.id = Uuid::new_v4();
                resource.parents = tracked.parents;
                resource.parent_proofs = tracked.proofs;
                Some(Arc::new(vec![resource]))
            } else {
                files
                    .map(|paths| {
                        let mut seen = std::collections::HashSet::new();
                        paths
                            .into_iter()
                            .filter_map(|file| {
                                let checked = (|| {
                                    let name = file
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .ok_or(DeviceError::UnsupportedResource)?;
                                    discovery::eligible_parent(&root, &[], &[], name.as_ref())?;
                                    let mut resource = root
                                        .mutation_resource(name)?
                                        .ok_or(DeviceError::UnknownFile)?;
                                    if !seen.insert(catalog_keys(resource.identity).0) {
                                        return Err(DeviceError::InvalidRequest);
                                    }
                                    resource.id = Uuid::new_v4();
                                    Ok(resource)
                                })();
                                match checked {
                                    Err(DeviceError::ExcludedResource) => None,
                                    other => Some(other),
                                }
                            })
                            .collect::<Result<Vec<_>, DeviceError>>()
                            .map(Arc::new)
                    })
                    .transpose()?
            };
            let mut label = display_label(
                path.file_name().ok_or(DeviceError::UnsupportedResource)?,
                "Selected folder",
            );
            if let Some(files) = &picked_files {
                label = if files.len() == 1 {
                    display_label(&files[0].name, "Selected file")
                } else {
                    format!("{} files in {label}", files.len())
                        .chars()
                        .take(255)
                        .collect()
                };
            }
            let scope = Scope {
                scope_id: Uuid::new_v4(),
                label,
                capabilities: ["discover", "read"],
            };
            Ok::<_, DeviceError>((scope, root, path, picked_files))
        });
        let mut session = self.0.lock().unwrap();
        if session.picker != Some(ticket) {
            return Err(DeviceError::Cancelled);
        }
        session.picker = None;
        if !session.accept_picker || !session.ready {
            return Err(DeviceError::Cancelled);
        }
        if session.mutation.is_some() {
            return Err(DeviceError::Busy);
        }
        match opened.transpose()? {
            Some((scope, root, selected_path, picked_files)) => {
                Self::cancel_active(&mut session);
                session.active = Some(Grant {
                    scope: scope.clone(),
                    root: Arc::new(root),
                    selected_path,
                    picked_files,
                    resources: Arc::default(),
                    listing: None,
                    workspace: None,
                    discovery_scan: None,
                    catalog_cancelled: Arc::new(AtomicBool::new(false)),
                    scope_cancelled: Arc::new(AtomicBool::new(false)),
                    last_request: 0,
                    cancelled_next: false,
                });
                Ok(Selection::Selected { scope })
            }
            None => Ok(Selection::Cancelled),
        }
    }

    pub fn abandon_picker(&self, ticket: Uuid) {
        let mut session = self.0.lock().unwrap();
        if session.picker == Some(ticket) {
            session.picker = None;
            session.accept_picker = false;
        }
    }

    pub fn clear(&self, id: &str) -> Result<(), DeviceError> {
        let id = parse_scope(id)?;
        let mut session = self.0.lock().unwrap();
        if session.mutation.is_some() {
            return Err(DeviceError::Busy);
        }
        if session.active.as_ref().map(|grant| grant.scope.scope_id) != Some(id) {
            return Err(DeviceError::ScopeInactive);
        }
        Self::cancel_active(&mut session);
        session.active = None;
        session.accept_picker = false;
        Ok(())
    }

    pub fn cancel(&self, scope: &str, request: u32) -> Result<(), DeviceError> {
        let scope = parse_scope(scope)?;
        let mut session = self.0.lock().unwrap();
        if session
            .operation
            .as_ref()
            .is_some_and(|operation| operation.scope == scope && operation.request == request)
        {
            Self::cancel_active(&mut session);
            return Ok(());
        }
        let grant = session
            .active
            .as_mut()
            .filter(|grant| grant.scope.scope_id == scope)
            .ok_or(DeviceError::ScopeInactive)?;
        if grant.last_request.checked_add(1) == Some(request) {
            grant.cancelled_next = true;
        }
        Ok(())
    }

    pub fn start(
        &self,
        scope: &str,
        request: u32,
        file: Option<&str>,
    ) -> Result<Option<Work>, DeviceError> {
        let scope = parse_scope(scope)?;
        let mut session = self.0.lock().unwrap();
        let busy = session.operation.is_some() || session.mutation.is_some();
        let grant = session
            .active
            .as_mut()
            .filter(|grant| grant.scope.scope_id == scope)
            .ok_or(DeviceError::ScopeInactive)?;
        if grant.last_request.checked_add(1) != Some(request) {
            return Err(DeviceError::InvalidRequest);
        }
        grant.last_request = request;
        if std::mem::take(&mut grant.cancelled_next) {
            return Ok(None);
        }
        if busy {
            return Err(DeviceError::Busy);
        }
        let resource = file
            .map(|file| {
                let id = parse_scope(file)?;
                grant
                    .resources
                    .get(&id)
                    .cloned()
                    .ok_or(DeviceError::UnknownFile)
            })
            .transpose()?;
        let root = Arc::clone(&grant.root);
        let picked_files = grant.picked_files.clone();
        let operation = Operation {
            discovering: file.is_none(),
            scope,
            request,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        session.operation = Some(operation.clone());
        Ok(Some(Work {
            operation,
            root,
            resource,
            picked_files,
        }))
    }

    #[cfg(test)]
    pub fn run_discovery(&self, work: Work) -> Result<Discovery, DeviceError> {
        self.discover_and_reconcile(work, None)
    }

    #[cfg(test)]
    pub fn discover_and_reconcile(
        &self,
        work: Work,
        persistence: Option<&Result<crate::persistence::Store, crate::persistence::Error>>,
    ) -> Result<Discovery, DeviceError> {
        self.reconcile_discovery(work, persistence, true, None)
    }

    pub(crate) fn reconcile_discovery(
        &self,
        work: Work,
        persistence: Option<&Result<crate::persistence::Store, crate::persistence::Error>>,
        recover_filesystem: bool,
        progress: Option<&mut dyn FnMut(DiscoveryBatch)>,
    ) -> Result<Discovery, DeviceError> {
        let streaming = progress.is_some();
        let started_at = crate::persistence::now();
        let full_scope = work.picked_files.is_none();
        let recovery_ok = !recover_filesystem
            || !full_scope
            || persistence
                .and_then(|store| store.as_ref().ok())
                .is_none_or(|store| {
                    mutation::recover(&work.root, store, &work.operation.cancelled, || true).is_ok()
                });
        let tracked = persistence
            .filter(|_| full_scope)
            .and_then(|store| store.as_ref().ok())
            .map(|store| {
                work.root
                    .persistent_key()
                    .map_err(|_| crate::persistence::Error::Unavailable)
                    .and_then(|key| {
                        tauri::async_runtime::block_on(
                            store.tracked_locations(key, work.operation.cancelled.clone()),
                        )
                    })
            })
            .transpose();
        let recovery_ok = recovery_ok && tracked.is_ok();
        #[cfg(test)]
        let enumeration_start = std::time::Instant::now();
        // The optional observer only projects scan metadata for display.
        let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(files) = &work.picked_files {
                return Ok(discovery::scan_picked(
                    &work.root,
                    files,
                    &work.operation.cancelled,
                ));
            }
            discovery::scan(
                &work.root,
                &work.operation.cancelled,
                tracked.ok().flatten().unwrap_or_default(),
                progress,
            )
        }))
        .unwrap_or(Err(DeviceError::Unavailable));
        let label = {
            let mut session = self.0.lock().unwrap();
            let label = session
                .active
                .as_ref()
                .filter(|grant| grant.scope.scope_id == work.operation.scope)
                .filter(|_| !work.operation.cancelled.load(Ordering::Acquire))
                .map(|grant| {
                    if full_scope {
                        grant.scope.label.clone()
                    } else {
                        display_label(
                            grant.selected_path.file_name().unwrap_or_default(),
                            "Selected folder",
                        )
                    }
                });
            if (label.is_none() || scanned.is_err()) && owns_operation(&session, &work.operation) {
                session.operation = None;
            }
            label
        };
        let Some(label) = label else {
            return Ok(Discovery::cancelled());
        };
        let (mut result, resources) = scanned?;
        #[cfg(test)]
        let (enumeration_elapsed, writer_start) =
            (enumeration_start.elapsed(), std::time::Instant::now());
        let mut workspace = None;
        if let Some(persistence) = persistence {
            let reconciled = match (persistence, work.root.persistent_key()) {
                (Ok(store), Ok(key)) if recovery_ok => result
                    .catalog_scan(started_at, key, label, &resources)
                    .map(|scan| {
                        workspace = tauri::async_runtime::block_on(
                            store.reconcile_bound(scan, work.operation.cancelled.clone()),
                        )
                        .ok();
                        workspace.is_some()
                    })
                    .unwrap_or(true),
                _ => false,
            };
            if !reconciled {
                result.persistence = Some("unavailable");
            }
        }
        if work.operation.cancelled.load(Ordering::Acquire) {
            return Ok(Discovery::cancelled());
        }
        let resources = Arc::new(
            resources
                .into_iter()
                .map(|resource| (resource.id, resource))
                .collect(),
        );
        let mut session = self.0.lock().unwrap();
        if !owns_operation(&session, &work.operation) {
            return Ok(Discovery::cancelled());
        }
        session.operation = None;
        let Some(grant) = session
            .active
            .as_mut()
            .filter(|grant| grant.scope.scope_id == work.operation.scope)
            .filter(|_| !work.operation.cancelled.load(Ordering::Acquire))
        else {
            return Ok(Discovery::cancelled());
        };
        #[cfg(test)]
        let (writer_elapsed, publication_start) =
            (writer_start.elapsed(), std::time::Instant::now());
        let generation = Uuid::new_v4();
        result.file_count = Some(result.files.len());
        let files = std::mem::take(&mut result.files);
        let directories = std::mem::take(&mut result.directories);
        if streaming && matches!(result.status, discovery::ScanStatus::Complete) {
            result.streamed_directory_count = Some(directories.len());
        }
        result.generation = Some(generation);
        let page = ListingPage::new(&files, &directories, 0);
        result.next_offset = page.next_offset;
        result.files = page.files;
        result.directories = page.directories;
        grant.catalog_cancelled.store(true, Ordering::Release);
        grant.catalog_cancelled = Arc::new(AtomicBool::new(false));
        grant.listing = Some((generation, files, directories));
        let (workspace, scan) = workspace.unzip();
        result.workspace_id = workspace.clone();
        grant.workspace = workspace;
        grant.discovery_scan = scan;
        grant.resources = resources;
        #[cfg(test)]
        if grant.resources.len() == discovery::TEST_SCALE && persistence.is_some() {
            eprintln!(
                "10,000-file rediscovery phases: enumerate={enumeration_elapsed:?}, reconcile={writer_elapsed:?}, publish={:?}",
                publication_start.elapsed()
            );
        }
        Ok(result)
    }

    pub(crate) fn exclusion_directories(
        &self,
        scope: Uuid,
        listing: Uuid,
    ) -> Result<Vec<(Uuid, Vec<u8>)>, DeviceError> {
        let state = self.0.lock().unwrap();
        let (_, _, directories) = state
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .and_then(|grant| grant.listing.as_ref())
            .filter(|(generation, _, _)| *generation == listing)
            .ok_or(DeviceError::ScopeInactive)?;
        Ok(directories
            .iter()
            .filter(|node| !node.path.is_empty())
            .filter_map(|node| Some((node.id, node.proofs.last()?.clone())))
            .collect())
    }

    pub(crate) fn organization_directories(
        &self,
        scope: Uuid,
        listing: Uuid,
    ) -> Result<Vec<(Vec<String>, mutation::Parents)>, DeviceError> {
        let state = self.0.lock().unwrap();
        let (_, _, directories) = state
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .and_then(|grant| grant.listing.as_ref())
            .filter(|(generation, _, _)| *generation == listing)
            .ok_or(DeviceError::ScopeInactive)?;
        Ok(directories
            .iter()
            .filter(|node| !node.path.is_empty())
            .map(|node| (node.path.clone(), node.proofs.clone()))
            .collect())
    }

    pub(crate) fn organization_scan(
        &self,
        scope: Uuid,
        generation: Uuid,
    ) -> Result<i64, DeviceError> {
        let state = self.0.lock().unwrap();
        state
            .active
            .as_ref()
            .filter(|grant| {
                grant.scope.scope_id == scope
                    && grant
                        .listing
                        .as_ref()
                        .is_some_and(|(id, _, _)| *id == generation)
            })
            .and_then(|grant| grant.discovery_scan)
            .ok_or(DeviceError::ScopeInactive)
    }

    pub(crate) fn catalog_workspace(&self, scope: &str) -> Result<String, DeviceError> {
        let scope = parse_scope(scope)?;
        self.0
            .lock()
            .unwrap()
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .and_then(|grant| grant.workspace.clone())
            .ok_or(DeviceError::ScopeInactive)
    }

    pub(crate) fn cached_listing_keys(
        &self,
        scope: &str,
        files: &[Uuid],
    ) -> Result<(String, Vec<(Uuid, Vec<u8>)>), DeviceError> {
        let scope = parse_scope(scope)?;
        let state = self.0.lock().unwrap();
        let grant = state
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .ok_or(DeviceError::ScopeInactive)?;
        let workspace = grant.workspace.clone().ok_or(DeviceError::ScopeInactive)?;
        let keys = files
            .iter()
            .filter_map(|id| {
                let resource = grant.resources.get(id)?;
                Some((*id, catalog_keys(resource.identity).0))
            })
            .collect();
        Ok((workspace, keys))
    }

    pub(crate) fn catalog_resource(
        &self,
        scope: &str,
        file: Uuid,
    ) -> Result<CatalogResource, DeviceError> {
        let scope = parse_scope(scope)?;
        let session = self.0.lock().unwrap();
        if session.mutation.is_some() {
            return Err(DeviceError::Busy);
        }
        let grant = session
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .ok_or(DeviceError::ScopeInactive)?;
        let workspace = grant.workspace.clone().ok_or(DeviceError::Unavailable)?;
        let resource = grant
            .resources
            .get(&file)
            .ok_or(DeviceError::UnknownFile)?
            .clone();
        let (object, stamp) = catalog_keys(resource.identity);
        Ok(CatalogResource {
            workspace,
            object,
            stamp,
            root: grant.root.clone(),
            resource,
            cancelled: grant.catalog_cancelled.clone(),
        })
    }

    pub fn listing_page(
        &self,
        scope_id: &str,
        generation: Uuid,
        offset: usize,
    ) -> Result<ListingPage, DeviceError> {
        let scope = parse_scope(scope_id)?;
        let session = self.0.lock().unwrap();
        let (_, files, directories) = session
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .and_then(|grant| grant.listing.as_ref())
            .filter(|(current, _, _)| *current == generation)
            .ok_or(DeviceError::ScopeInactive)?;
        if offset == 0
            || offset >= files.len() + directories.len()
            || offset % discovery::PAGE_SIZE != 0
        {
            return Err(DeviceError::InvalidRequest);
        }
        Ok(ListingPage::new(files, directories, offset))
    }

    pub fn run_read(
        &self,
        work: Work,
        limit: usize,
        mode: ReadMode,
    ) -> Result<Vec<u8>, DeviceError> {
        let result = std::panic::catch_unwind(|| {
            let resource = work.resource.as_ref().ok_or(DeviceError::UnknownFile)?;
            discovery::check_file(&work.root, resource)?;
            let start = std::time::Instant::now();
            let bytes = read::read(
                &work.root,
                resource,
                limit,
                &work.operation.cancelled,
                start,
            )?;
            match mode {
                #[cfg(test)]
                ReadMode::Content => Ok(bytes),
                ReadMode::ImagePreview => {
                    preview::thumbnail(&bytes, &work.operation.cancelled, start)
                }
            }
        })
        .unwrap_or(Err(DeviceError::Unavailable));
        let mut session = self.0.lock().unwrap();
        if !owns_operation(&session, &work.operation) {
            return Err(DeviceError::Cancelled);
        }
        session.operation = None;
        if session.active.as_ref().map(|grant| grant.scope.scope_id) != Some(work.operation.scope)
            || work.operation.cancelled.load(Ordering::Acquire)
        {
            return Err(DeviceError::Cancelled);
        }
        result
    }

    #[cfg(test)]
    fn discover(&self, scope: &str, request: u32) -> Result<Discovery, DeviceError> {
        self.start(scope, request, None)?.map_or_else(
            || Ok(Discovery::cancelled()),
            |work| self.run_discovery(work),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_rejects_in_flight_picker_and_blocks_admission_until_ready() {
        let state = DeviceState::default();
        state.page_ready();
        let picker = state.begin_picker().unwrap();
        state.page_loading();
        assert_eq!(state.begin_picker(), Err(DeviceError::ScopeInactive));
        state.page_ready();
        assert_eq!(state.begin_picker(), Err(DeviceError::Busy));
        assert!(matches!(
            state.finish_picker(picker, None),
            Err(DeviceError::Cancelled)
        ));
        assert!(state.begin_picker().is_ok());
    }

    #[test]
    fn cancelled_picker_releases_admission_and_replay_is_rejected() {
        let state = DeviceState::default();
        state.page_ready();
        let old = state.begin_picker().unwrap();
        assert!(matches!(
            state.finish_picker(old, None),
            Ok(Selection::Cancelled)
        ));
        let next = state.begin_picker().unwrap();
        assert!(matches!(
            state.finish_picker(old, None),
            Err(DeviceError::Cancelled)
        ));
        assert!(matches!(
            state.finish_picker(next, None),
            Ok(Selection::Cancelled)
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn replacement_revokes_old_id_and_clear_invalidates_pending_selection() {
        let base = std::path::Path::new("/private/tmp").join(format!("movroot-{}", Uuid::new_v4()));
        let first = base.join("first");
        let second = base.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let state = DeviceState::default();
        state.page_ready();
        let first_ticket = state.begin_picker().unwrap();
        let Selection::Selected { scope: previous } =
            state.finish_picker(first_ticket, Some(first)).unwrap()
        else {
            panic!("expected a scope")
        };
        let next_ticket = state.begin_picker().unwrap();
        let Selection::Selected { scope } = state
            .finish_picker(next_ticket, Some(second.clone()))
            .unwrap()
        else {
            panic!("expected a replacement")
        };
        assert_eq!(
            state.clear(&previous.scope_id.to_string()),
            Err(DeviceError::ScopeInactive)
        );
        let pending = state.begin_picker().unwrap();
        state.clear(&scope.scope_id.to_string()).unwrap();
        assert!(matches!(
            state.finish_picker(pending, Some(second)),
            Err(DeviceError::Cancelled)
        ));
        assert!(state.0.lock().unwrap().active.is_none());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn library_file_rescan_reads_only_the_tracked_nested_file() {
        use crate::persistence::{
            Store,
            library::FileAccess,
            search::tests::{seed, semantic},
        };
        use sha2::{Digest, Sha256};

        let base = std::path::Path::new("/private/tmp").join(format!("movroot-{}", Uuid::new_v4()));
        let folder = base.join("workspace");
        std::fs::create_dir_all(folder.join("Nested")).unwrap();
        std::fs::write(folder.join("Nested/chosen.txt"), "fixture").unwrap();
        std::fs::write(folder.join("sibling.txt"), "sibling").unwrap();
        let storage = Store::start(&base.join("catalog"));
        let store = storage.as_ref().unwrap();
        let state = DeviceState::default();
        state.page_ready();
        let Selection::Selected { scope } = state
            .finish_picker(state.begin_picker().unwrap(), Some(folder))
            .unwrap()
        else {
            panic!("expected the folder to be selected");
        };
        let work = state
            .start(&scope.scope_id.to_string(), 1, None)
            .unwrap()
            .unwrap();
        state.discover_and_reconcile(work, Some(&storage)).unwrap();
        let registration = state.library_registration(scope.scope_id).unwrap();
        let workspace = registration.workspace.clone();
        tauri::async_runtime::block_on(store.write(move |db| {
            let mut analyses = Vec::new();
            for (name, contents) in [("chosen.txt", "fixture"), ("sibling.txt", "sibling")] {
                let version = db.query_row(
                    "SELECT v.id FROM file_versions v JOIN files f ON f.id=v.file_id
                     WHERE f.workspace_id=?1 AND f.display_name=?2",
                    rusqlite::params![workspace, name],
                    |row| row.get::<_, String>(0),
                )?;
                analyses.push((
                    version,
                    Sha256::digest(contents).into(),
                    semantic(contents, "Fixture"),
                ));
            }
            seed(db, &workspace, &analyses)
        }))
        .unwrap();
        let row = |query: &str| {
            let page =
                tauri::async_runtime::block_on(store.library_files(query.into(), None, 0, 5))
                    .unwrap();
            serde_json::to_value(page).unwrap()["rows"][0].clone()
        };
        let before = row("chosen");
        let sibling = row("sibling");
        let id = before["id"].as_str().unwrap().to_owned();
        assert!(matches!(
            tauri::async_runtime::block_on(store.library_file_locator(id.clone())).unwrap(),
            Some(FileAccess::Unregistered)
        ));
        tauri::async_runtime::block_on(store.register_library_source(registration)).unwrap();
        let Some(FileAccess::Registered(locator)) =
            tauri::async_runtime::block_on(store.library_file_locator(id)).unwrap()
        else {
            panic!("expected registered authorization");
        };
        let Selection::Selected { scope } = state.reopen_library_file(locator).unwrap() else {
            panic!("expected the tracked file to be selected");
        };
        std::thread::sleep(std::time::Duration::from_millis(3));
        let work = state
            .start(&scope.scope_id.to_string(), 1, None)
            .unwrap()
            .unwrap();
        let listing =
            serde_json::to_value(state.discover_and_reconcile(work, Some(&storage)).unwrap())
                .unwrap();
        let files = listing["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["displayName"], "chosen.txt");
        assert_eq!(files[0]["parentPath"], serde_json::json!(["Nested"]));
        let after = row("chosen");
        assert_eq!(after["version"], before["version"]);
        assert!(after["lastScan"].as_i64().unwrap() > before["lastScan"].as_i64().unwrap());
        assert_eq!(row("sibling")["lastScan"], sibling["lastScan"]);
        drop(storage);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn workflow_exclusions_survive_reopening_and_cover_new_nested_files() {
        use crate::persistence::{Error, Store};

        let fixture = std::path::Path::new("/private/tmp")
            .join(format!("movroot-exclusions-{}", Uuid::new_v4()));
        let root = fixture.join("workspace");
        let database = fixture.join("store");
        std::fs::create_dir_all(root.join("Projects/Nested")).unwrap();
        for file in [
            "Projects/Nested/old.txt",
            "omit.txt",
            "keep.txt",
            ".DS_Store",
            "Thumbs.db",
            "Projects/Desktop.ini",
            "Projects/._old.txt",
        ] {
            std::fs::write(root.join(file), "synthetic fixture").unwrap();
        }
        let open = |storage: &Result<Store, Error>| {
            let state = DeviceState::default();
            state.page_ready();
            let ticket = state.begin_picker().unwrap();
            let Selection::Selected { scope } =
                state.finish_picker(ticket, Some(root.clone())).unwrap()
            else {
                panic!("expected a scoped workspace");
            };
            let scope = scope.scope_id;
            let work = state.start(&scope.to_string(), 1, None).unwrap().unwrap();
            let scan = state.discover_and_reconcile(work, Some(storage)).unwrap();
            let generation = scan.generation.unwrap();
            let ids = state.listing_files(scope, generation).unwrap();
            let (_, resources) = state.scoped_selection(scope, generation, &ids).unwrap();
            (
                scope,
                generation,
                scan.workspace_id.unwrap(),
                state,
                resources,
            )
        };
        let storage = Store::start(&database);
        let (scope, generation, workspace, state, resources) = open(&storage);
        assert_eq!(resources.len(), 3, "OS metadata is outside the listing");
        let projects = state
            .organization_directories(scope, generation)
            .unwrap()
            .into_iter()
            .find(|(path, _)| path == &["Projects"])
            .unwrap()
            .1
            .pop()
            .unwrap();
        let omitted = resources
            .iter()
            .find(|file| file.name() == "omit.txt")
            .unwrap();
        let keep = resources
            .iter()
            .find(|file| file.name() == "keep.txt")
            .unwrap();
        let old_omitted_id = omitted.file_id();
        tauri::async_runtime::block_on(async {
            let store = storage.as_ref().unwrap();
            store
                .set_exclusion(workspace.clone(), "folder", projects, true)
                .await
                .unwrap();
            store
                .set_exclusion(workspace.clone(), "file", omitted.object.clone(), true)
                .await
                .unwrap();
            store
                .set_exclusion(workspace.clone(), "proposalFile", keep.object.clone(), true)
                .await
                .unwrap();
        });
        drop(storage);
        std::fs::write(root.join("Projects/Nested/new.txt"), "new nested fixture").unwrap();
        let reopened = (0..1000)
            .find_map(|_| match Store::start(&database) {
                Err(Error::Busy) => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    None
                }
                result => Some(result),
            })
            .expect("the previous store releases its lock");
        let (_, _, current, _, resources) = open(&reopened);
        assert_eq!(workspace, current);
        let exclusions =
            tauri::async_runtime::block_on(reopened.as_ref().unwrap().exclusions(current)).unwrap();
        let omitted = resources
            .iter()
            .find(|file| file.name() == "omit.txt")
            .unwrap();
        assert_ne!(omitted.file_id(), old_omitted_id);
        for source in &resources {
            assert_eq!(
                exclusions.blocks_analysis(source),
                source.name() != "keep.txt"
            );
            assert_eq!(
                exclusions.proposal_files.contains(&source.object),
                source.name() == "keep.txt"
            );
        }
        assert_eq!(resources.len(), 4);
        assert!(root.join("Projects/Nested/new.txt").is_file());
        assert!(root.join("omit.txt").is_file());
        drop(reopened);
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn discovery_streams_bounded_batches_without_publishing_an_incomplete_listing() {
        let root =
            std::path::Path::new("/private/tmp").join(format!("movroot-stream-{}", Uuid::new_v4()));
        let branch = root.join("Nested/Child");
        std::fs::create_dir_all(&branch).unwrap();
        for index in 0..600 {
            std::fs::write(branch.join(format!("{index:04}.txt")), "fixture").unwrap();
        }
        let state = DeviceState::default();
        state.page_ready();
        let ticket = state.begin_picker().unwrap();
        let Selection::Selected { scope } =
            state.finish_picker(ticket, Some(root.clone())).unwrap()
        else {
            panic!("expected a scoped folder");
        };
        let id = scope.scope_id;
        let work = state.start(&id.to_string(), 1, None).unwrap().unwrap();
        let mut files = std::collections::HashSet::new();
        let mut directories = std::collections::HashSet::new();
        let mut packets = 0;
        let finished = state
            .reconcile_discovery(
                work,
                None,
                true,
                Some(&mut |batch| {
                    let batch = serde_json::to_value(batch).unwrap();
                    let added_folders = batch["directories"].as_array().unwrap();
                    let added_files = batch["files"].as_array().unwrap();
                    assert!(added_files.len() + added_folders.len() <= discovery::PAGE_SIZE);
                    if packets == 0 {
                        assert_eq!(added_folders.len(), 1);
                        assert!(added_files.is_empty());
                    }
                    packets += 1;
                    assert_eq!(state.listing_files(id, Uuid::nil()), Err(DeviceError::Busy));
                    for folder in added_folders {
                        if let Some(parent) = folder["parentId"].as_str() {
                            assert!(directories.contains(parent));
                        }
                        directories.insert(folder["id"].as_str().unwrap().to_owned());
                    }
                    for file in added_files {
                        assert!(directories.contains(file["parentId"].as_str().unwrap()));
                        assert!(
                            files
                                .insert(Uuid::parse_str(file["fileId"].as_str().unwrap()).unwrap())
                        );
                    }
                }),
            )
            .unwrap();
        let generation = finished.generation.unwrap();
        let published = state.listing_files(id, generation).unwrap();
        assert_eq!(finished.streamed_directory_count, Some(directories.len()));
        assert!(packets > 2);
        assert_eq!(published.len(), 600);
        assert!(published.iter().all(|id| files.contains(id)));

        let work = state.start(&id.to_string(), 2, None).unwrap().unwrap();
        let cancelled = work.operation.cancelled.clone();
        let stopped = state
            .reconcile_discovery(
                work,
                None,
                true,
                Some(&mut |batch| {
                    if !serde_json::to_value(batch).unwrap()["files"]
                        .as_array()
                        .unwrap()
                        .is_empty()
                    {
                        cancelled.store(true, Ordering::Release);
                    }
                }),
            )
            .unwrap();
        assert!(stopped.generation.is_none());
        assert_eq!(state.listing_files(id, generation).unwrap(), published);

        let old = state.start(&id.to_string(), 3, None).unwrap().unwrap();
        state.cancel(&id.to_string(), 3).unwrap();
        let next = state.start(&id.to_string(), 4, None).unwrap().unwrap();
        assert!(state.run_discovery(old).unwrap().generation.is_none());
        assert_eq!(state.listing_files(id, generation), Err(DeviceError::Busy));
        assert!(state.run_discovery(next).unwrap().generation.is_some());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recursive_listing_distinguishes_duplicate_names_and_keeps_empty_directories() {
        let fixture = std::path::PathBuf::from("/private/tmp")
            .join(format!("movroot-nested-{}", Uuid::new_v4()));
        for dir in [
            "Outer/Nested",
            "Empty",
            ".git",
            ".Hidden",
            "node_modules/lib",
            "project/target/debug",
            "target",
            "dist",
            "__pycache__",
        ] {
            std::fs::create_dir_all(fixture.join(dir)).unwrap();
        }
        for file in [
            "same.txt",
            "Outer/Nested/same.txt",
            ".git/ignored.txt",
            ".Hidden/note.txt",
            "Outer/Nested/.secret.txt",
            "node_modules/lib/generated.txt",
            "project/Cargo.toml",
            "project/target/debug/generated.txt",
            "target/real-notes.txt",
            "dist/user-document.txt",
            "__pycache__/generated.txt",
            "Desktop.ini",
        ] {
            std::fs::write(fixture.join(file), "fixture bytes").unwrap();
        }
        std::os::unix::fs::symlink(fixture.join("Outer"), fixture.join("Alias")).unwrap();
        let state = DeviceState::default();
        state.page_ready();
        let ticket = state.begin_picker().unwrap();
        let Selection::Selected { scope } =
            state.finish_picker(ticket, Some(fixture.clone())).unwrap()
        else {
            panic!("expected scope");
        };
        let scope_id = scope.scope_id.to_string();
        let listing = serde_json::to_value(state.discover(&scope_id, 1).unwrap()).unwrap();
        let files = listing["files"].as_array().unwrap();
        let dirs = listing["directories"].as_array().unwrap();
        assert_eq!(files.len(), 5);
        let duplicates = files
            .iter()
            .filter(|file| file["displayName"] == "same.txt")
            .collect::<Vec<_>>();
        assert_eq!(duplicates.len(), 2);
        assert_ne!(duplicates[0]["parentId"], duplicates[1]["parentId"]);
        assert!(
            dirs.iter()
                .any(|row| row["name"] == "Empty" && row["selectable"] == true)
        );
        assert_eq!(listing["status"], "complete");
        assert!(!dirs.iter().any(|row| {
            [".git", ".Hidden", "node_modules", "__pycache__"]
                .contains(&row["name"].as_str().unwrap())
        }));
        assert!(
            files
                .iter()
                .any(|row| row["displayName"] == "real-notes.txt")
        );
        assert!(
            files
                .iter()
                .any(|row| row["displayName"] == "user-document.txt")
        );
        assert!(
            files
                .iter()
                .any(|row| row["parentPath"] == serde_json::json!(["Outer", "Nested"]))
        );
        assert!(files.iter().all(|row| row["displayName"] != ".secret.txt"));
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn hidden_files_and_renamed_hidden_ancestors_leave_the_active_catalog() {
        use crate::persistence::Store;

        #[cfg(target_os = "macos")]
        let temp = std::path::PathBuf::from("/private/tmp");
        #[cfg(windows)]
        let temp = std::env::temp_dir();
        let base = temp.join(format!("movroot-hidden-{}", Uuid::new_v4()));
        let folder = base.join("workspace");
        std::fs::create_dir_all(folder.join("Visible/Deep")).unwrap();
        std::fs::create_dir_all(folder.join("Native/Deep")).unwrap();
        for name in [
            "keep.txt",
            "Visible/Deep/dot-child.txt",
            "Native/Deep/flag-child.txt",
            "flag-file.txt",
        ] {
            std::fs::write(folder.join(name), "test fixture").unwrap();
        }
        let storage = Store::start(&base.join("catalog"));
        let state = DeviceState::default();
        state.page_ready();
        let Selection::Selected { scope } = state
            .finish_picker(state.begin_picker().unwrap(), Some(folder.clone()))
            .unwrap()
        else {
            panic!("expected a folder grant");
        };
        let scan = |request| {
            let work = state
                .start(&scope.scope_id.to_string(), request, None)
                .unwrap()
                .unwrap();
            state.discover_and_reconcile(work, Some(&storage)).unwrap()
        };
        let first = scan(1);
        assert_eq!(first.file_count, Some(4));
        let old_selected = state
            .listing_files(scope.scope_id, first.generation.unwrap())
            .unwrap();
        let (_, sources) = state
            .scoped_selection(scope.scope_id, first.generation.unwrap(), &old_selected)
            .unwrap();
        let flag = sources
            .iter()
            .find(|source| source.name() == "flag-file.txt")
            .unwrap();
        std::fs::rename(folder.join("Visible"), folder.join(".Hidden")).unwrap();
        for name in ["Native", "flag-file.txt"] {
            #[cfg(target_os = "macos")]
            let hidden = std::process::Command::new("/usr/bin/chflags")
                .arg("hidden")
                .arg(folder.join(name))
                .status()
                .unwrap();
            #[cfg(windows)]
            let hidden = std::process::Command::new("attrib.exe")
                .arg("+H")
                .arg(folder.join(name))
                .status()
                .unwrap();
            assert!(hidden.success());
        }
        assert_eq!(flag.digest(), Err(DeviceError::ExcludedResource));
        assert!(matches!(
            flag.prepare_for_run(preparation::ImageMode::Prepared, &AtomicBool::new(false)),
            Err(DeviceError::ExcludedResource)
        ));

        let second = scan(2);
        assert_eq!(second.file_count, Some(1));
        assert_eq!(
            serde_json::to_value(&second.files[0]).unwrap()["displayName"],
            "keep.txt"
        );
        let counts = tauri::async_runtime::block_on(storage.as_ref().unwrap().read(|db| {
            Ok(db.query_row(
                "SELECT (SELECT count(*) FROM files WHERE removed_at IS NULL),
                 (SELECT count(*) FROM files), (SELECT count(*) FROM discovery_run_files)",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )?)
        }))
        .unwrap();
        assert_eq!(counts, (1, 4, 5));
        assert!(folder.join(".Hidden/Deep/dot-child.txt").is_file());
        assert!(folder.join("Native/Deep/flag-child.txt").is_file());
        assert!(folder.join("flag-file.txt").is_file());
        drop(storage);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn discovery_pages_above_forty_thousand_and_invalidates_the_previous_listing() {
        #[cfg(target_os = "macos")]
        let temp = std::path::PathBuf::from("/private/tmp");
        #[cfg(windows)]
        let temp = std::env::temp_dir();
        let path = temp.join(format!("movroot-discovery-{}", Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let state = DeviceState::default();
        state.page_ready();
        let ticket = state.begin_picker().unwrap();
        let Selection::Selected { scope } =
            state.finish_picker(ticket, Some(path.clone())).unwrap()
        else {
            panic!("expected scope")
        };
        let key = scope.scope_id.to_string();
        let empty = serde_json::to_value(state.discover(&key, 1).unwrap()).unwrap();
        assert_eq!(empty["status"], "complete");
        assert!(empty["files"].as_array().unwrap().is_empty());
        std::fs::write(path.join("é.txt"), b"sample").unwrap();
        let first = serde_json::to_value(state.discover(&key, 2).unwrap()).unwrap();
        let row = &first["files"][0];
        assert_eq!(row["displayName"], "é.txt");
        assert_eq!(row["sizeBytes"], 6);
        let previous = row["fileId"].as_str().unwrap();
        let in_flight = state.start(&key, 3, None).unwrap().unwrap();
        state.cancel(&key, 3).unwrap();
        let cancelled = serde_json::to_value(state.run_discovery(in_flight).unwrap()).unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert!(cancelled.get("generation").is_none());
        assert!(cancelled["files"].as_array().unwrap().is_empty());
        assert!(matches!(
            state.discover(&key, 3),
            Err(DeviceError::InvalidRequest)
        ));
        let scale = std::env::var_os("MOVROOT_SYNTHETIC_SCAN_308K").is_some();
        let fixture_count = if scale { 308_453 } else { 40_000 };
        for index in 0..fixture_count {
            std::fs::File::create(path.join(format!("fixture-{index}.txt"))).unwrap();
        }
        let started = std::time::Instant::now();
        let result = if scale {
            let db = temp.join(format!("movroot-scale-catalog-{}", Uuid::new_v4()));
            let store = crate::persistence::Store::start(&db);
            let work = state.start(&key, 4, None).unwrap().unwrap();
            let result = state.discover_and_reconcile(work, Some(&store)).unwrap();
            let store = store.unwrap();
            let indexed =
                tauri::async_runtime::block_on(store.read(|connection| {
                    Ok(connection.query_row(
                        "SELECT count(*) FROM discovery_run_files",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                }))
                .unwrap();
            assert_eq!(indexed, (fixture_count + 1) as i64);
            eprintln!(
                "{indexed} synthetic observations reconciled in {:?}",
                started.elapsed()
            );
            drop(store);
            std::fs::remove_dir_all(db).unwrap();
            result
        } else {
            state.discover(&key, 4).unwrap()
        };
        assert!(serde_json::to_vec(&result).unwrap().len() <= 512 * 1024);
        let result = serde_json::to_value(result).unwrap();
        assert_eq!(result["status"], "complete");
        let files = result["files"].as_array().unwrap();
        assert_eq!(files.len(), discovery::PAGE_SIZE);
        let generation = Uuid::parse_str(result["generation"].as_str().unwrap()).unwrap();
        let mut next = Some(discovery::PAGE_SIZE);
        let mut count = files.len();
        while let Some(offset) = next {
            let page = state.listing_page(&key, generation, offset).unwrap();
            next = page.next_offset;
            let payload = serde_json::to_vec(&page).unwrap();
            assert!(payload.len() <= 512 * 1024);
            count += serde_json::from_slice::<serde_json::Value>(&payload).unwrap()["files"]
                .as_array()
                .unwrap()
                .len();
        }
        assert_eq!(count, fixture_count + 1);
        assert!(result["examined"].as_u64().unwrap() >= count as u64);
        assert!(files.iter().all(|file| file["fileId"] != previous));
        state.clear(&key).unwrap();
        assert!(matches!(
            state.discover(&key, 5),
            Err(DeviceError::ScopeInactive)
        ));
        std::fs::remove_dir_all(path).unwrap();
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn read_rejects_stale_replaced_and_multiply_linked_files() {
        #[cfg(target_os = "macos")]
        let temp = std::path::PathBuf::from("/private/tmp");
        #[cfg(windows)]
        let temp = std::env::temp_dir();
        let path = temp.join(format!("movroot-read-{}", Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let file = path.join("fixture.bin");
        std::fs::write(&file, [0, 255, 17, 128]).unwrap();
        let state = DeviceState::default();
        state.page_ready();
        let ticket = state.begin_picker().unwrap();
        let Selection::Selected { scope } =
            state.finish_picker(ticket, Some(path.clone())).unwrap()
        else {
            panic!("expected scope")
        };
        let key = scope.scope_id.to_string();
        let listing = serde_json::to_value(state.discover(&key, 1).unwrap()).unwrap();
        let id = listing["files"][0]["fileId"].as_str().unwrap();
        let work = state.start(&key, 2, Some(id)).unwrap().unwrap();
        assert_eq!(
            state.run_read(work, 4, ReadMode::Content).unwrap(),
            [0, 255, 17, 128]
        );
        let work = state.start(&key, 3, Some(id)).unwrap().unwrap();
        assert_eq!(
            state.run_read(work, 3, ReadMode::Content),
            Err(DeviceError::LimitExceeded)
        );
        let work = state.start(&key, 4, Some(id)).unwrap().unwrap();
        std::fs::hard_link(&file, path.join("second-link")).unwrap();
        assert_eq!(
            state.run_read(work, 4, ReadMode::Content),
            Err(DeviceError::ResourceChanged)
        );
        std::fs::remove_file(path.join("second-link")).unwrap();
        std::fs::rename(&file, path.join("retained")).unwrap();
        std::fs::write(&file, [1, 2, 3, 4]).unwrap();
        let work = state.start(&key, 5, Some(id)).unwrap().unwrap();
        assert_eq!(
            state.run_read(work, 4, ReadMode::Content),
            Err(DeviceError::ResourceChanged)
        );
        state.discover(&key, 6).unwrap();
        assert!(matches!(
            state.start(&key, 7, Some(id)),
            Err(DeviceError::UnknownFile)
        ));
        state.clear(&key).unwrap();
        assert!(matches!(
            state.start(&key, 8, Some(id)),
            Err(DeviceError::ScopeInactive)
        ));
        std::fs::remove_dir_all(path).unwrap();
    }
}

impl CatalogResource {
    pub(crate) fn relative_parent_proofs(&self) -> &mutation::Parents {
        &self.resource.parent_proofs
    }

    pub(crate) fn relative_parents(&self) -> &[String] {
        &self.resource.parents
    }

    pub(crate) fn exact_name(&self) -> Option<String> {
        self.resource.name.to_str().map(str::to_owned)
    }
    pub(crate) fn destination_absent(&self, name: &str) -> Result<bool, DeviceError> {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.root.destination_absent(name)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = name;
            Err(DeviceError::UnsupportedResource)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Missing,
    Directory(Vec<u8>),
    Occupied,
}

impl CatalogResource {
    pub(crate) fn probe_destination(&self, parts: &[&str]) -> Result<Destination, DeviceError> {
        #[cfg(any(target_os = "macos", windows))]
        {
            self.root.probe_destination(parts)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = parts;
            Err(DeviceError::UnsupportedResource)
        }
    }
}

pub(crate) mod mutation;

#[cfg(target_os = "macos")]
#[cfg(test)]
mod execution_tests {
    use super::*;
    use crate::{
        execution::contracts::{Action, Binding, Request},
        organization::plan::ApprovedOrganizationPlanV1,
        persistence::Store,
    };
    use rusqlite::params;
    use serde_json::json;

    #[test]
    fn root_apply_and_undo_keep_identity_and_journal_both_directions() {
        execution_fixture(false, false, false);
    }

    #[test]
    fn root_undo_recovers_from_mutation_before_settlement() {
        execution_fixture(false, true, false);
    }

    #[test]
    fn hierarchy_move_rediscovery_and_undo_keep_folders_and_cache() {
        execution_fixture(true, false, false);
    }

    #[test]
    fn nested_inverse_reconciles_once_after_unsettled_rename() {
        execution_fixture(true, true, false);
    }

    #[test]
    fn unsettled_mkdir_leaves_existing_directory_unattributed() {
        execution_fixture(true, false, true);
    }

    #[test]
    fn ceiling_apply_rediscover_and_inverse_preserve_independent_manifest() {
        use serde_json::json;
        use sha2::{Digest, Sha256};
        use std::{fs, os::unix::fs::MetadataExt, time::Instant};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(
            std::path::Path::new("/private/tmp")
                .join(format!("movroot-ceiling-{}", Uuid::new_v4())),
        );
        let scope_path = fixture.0.join("workspace");
        fs::create_dir_all(&scope_path).unwrap();
        let content = b"synthetic ceiling test";
        for index in 0..10_001 {
            fs::write(scope_path.join(format!("source-{index:05}.txt")), content).unwrap();
        }
        let manifest = |folder: &std::path::Path| {
            fs::read_dir(folder)
                .unwrap()
                .filter_map(|entry| {
                    let entry = entry.unwrap();
                    let stat = fs::symlink_metadata(entry.path()).unwrap();
                    stat.is_file().then(|| {
                        let hash =
                            <[u8; 32]>::from(Sha256::digest(fs::read(entry.path()).unwrap()));
                        (entry.file_name(), (stat.dev(), stat.ino(), hash))
                    })
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let original = manifest(&scope_path);
        assert_eq!(original.len(), 10_001);
        let store = Store::start(&fixture.0.join("db")).unwrap();
        let persistence = Ok(store.clone());
        let device = DeviceState::default();
        device.page_ready();
        let Selection::Selected { scope } = device
            .finish_picker(device.begin_picker().unwrap(), Some(scope_path.clone()))
            .unwrap()
        else {
            panic!("expected fixture scope");
        };
        let listing = |request| {
            device
                .discover_and_reconcile(
                    device
                        .start(&scope.scope_id.to_string(), request, None)
                        .unwrap()
                        .unwrap(),
                    Some(&persistence),
                )
                .unwrap()
                .generation
                .unwrap()
        };
        let binding = Binding {
            scope_id: scope.scope_id,
            listing_generation: listing(1),
        };
        let lease = Arc::new(
            device
                .mutation_lease(binding.scope_id, binding.listing_generation)
                .unwrap(),
        );
        let plan_id = Uuid::new_v4();
        let validation_id = Uuid::new_v4();
        let folder_id = Uuid::new_v4();
        let workspace = lease.workspace.clone();
        let scan = device
            .organization_scan(binding.scope_id, binding.listing_generation)
            .unwrap();
        let hash = <[u8; 32]>::from(Sha256::digest(content));
        tauri::async_runtime::block_on(store.write(move |db| {
            let mut query = db.prepare(
                "SELECT f.id,v.id,f.display_name FROM files f JOIN file_versions v ON v.file_id=f.id
                 WHERE f.workspace_id=?1 AND v.superseded_at IS NULL ORDER BY f.id"
            )?;
            let digest_hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
            let operations = query.query_map([&workspace], |row| Ok(json!({
                "fileId":row.get::<_,String>(0)?,"versionId":row.get::<_,String>(1)?,
                "sourceSha256":digest_hex,"destinationFolderId":folder_id,
                "targetName":row.get::<_,String>(2)?,"expectTargetMissing":true
            })))?.collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(operations.len(), 10_001);
            let approved: ApprovedOrganizationPlanV1 = serde_json::from_value(json!({
                "version":2,"workspaceId":workspace,"scanId":scan,"planId":plan_id,"editRevision":0,
                "validationSchema":1,"validationId":validation_id,
                "folders":[{"folderId":folder_id,"parentId":null,"segment":"Organized","kind":"create","expectedDirectory":{"kind":"missing"}}],
                "operations":operations
            })).unwrap();
            let (payload,digest) = approved.canonical().unwrap();
            db.execute("UPDATE file_versions SET source_sha256=?1 WHERE file_id IN (SELECT id FROM files WHERE workspace_id=?2)",
             params![hash.as_slice(),workspace])?;
            db.execute("INSERT INTO organization_runs(id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at,finished_at)
              VALUES ('proposal',?1,?2,'fixture','completed',1,'{}',1,1)",params![workspace,scan])?;
            db.execute("INSERT INTO organization_plans(id,run_id,completeness,created_at) VALUES (?1,'proposal','complete',1)",[plan_id.to_string()])?;
            db.execute("INSERT INTO organization_members(run_id,ordinal,alias,file_id,file_version_id,display_name,disposition)
              SELECT 'proposal', ROW_NUMBER() OVER (ORDER BY f.id)-1, f.id, f.id, v.id, f.display_name,'eligible'
              FROM files f JOIN file_versions v ON v.file_id=f.id WHERE f.workspace_id=?1",[&workspace])?;
            db.execute("INSERT INTO organization_items(plan_id,run_id,member_ordinal,disposition,decision)
              SELECT ?1,'proposal',ordinal,'place','accepted' FROM organization_members WHERE run_id='proposal'",[plan_id.to_string()])?;
            db.execute("INSERT INTO organization_validations VALUES (?1,?2,0,1,1,?3,'clear',?4)",
              params![validation_id.to_string(),plan_id.to_string(),digest.as_slice(),payload.to_string()])?;
            db.execute("UPDATE organization_plans SET approved_at=1,approval_sha256=?2,approval_json=?3,validation_id=?4 WHERE id=?1",
              params![plan_id.to_string(),digest.as_slice(),payload.to_string(),validation_id.to_string()])?;
            Ok(())
        })).unwrap();

        let run = Uuid::new_v4();
        let execute = |lease: &Arc<mutation::Lease>, id, binding, action| {
            let started = Instant::now();
            let outcome =
                tauri::async_runtime::block_on(crate::commands::execution::execute_fixture(
                    &store,
                    lease,
                    id,
                    Request {
                        binding,
                        action,
                        request_id: Uuid::new_v4(),
                    },
                ))
                .unwrap();
            assert_eq!(outcome, "completed");
            started.elapsed()
        };
        let apply_time = execute(
            &lease,
            run,
            binding,
            Action::Apply {
                plan_id,
                edit_revision: 0,
            },
        );
        drop(lease);
        assert!(manifest(&scope_path).is_empty());
        assert_eq!(original, manifest(&scope_path.join("Organized")));
        let read_started = Instant::now();
        let binding = Binding {
            listing_generation: listing(2),
            ..binding
        };
        let discovery_time = read_started.elapsed();
        assert_eq!(
            device
                .listing_files(binding.scope_id, binding.listing_generation)
                .unwrap()
                .len(),
            10_001
        );
        let lease = Arc::new(
            device
                .mutation_lease(binding.scope_id, binding.listing_generation)
                .unwrap(),
        );
        let undo_time = execute(
            &lease,
            Uuid::new_v4(),
            binding,
            Action::Undo { apply_run_id: run },
        );
        assert_eq!(original, manifest(&scope_path));
        assert!(manifest(&scope_path.join("Organized")).is_empty());
        eprintln!(
            "Physical 10,000 files: apply={apply_time:?}, rediscover={discovery_time:?}, undo={undo_time:?}"
        );
    }

    fn execution_fixture(nested: bool, interrupt_undo: bool, interrupt_folder: bool) {
        let fresh = !nested && !interrupt_undo && !interrupt_folder;
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let path = std::path::Path::new("/private/tmp")
            .join(format!("movroot-execution-{}", Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let fixture = Fixture(path);
        let workspace = fixture.0.join("fixture");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::write(workspace.join("first.txt"), b"synthetic test content").unwrap();
        let identity = |name: &str| {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::symlink_metadata(workspace.join(name)).unwrap();
            assert!(metadata.is_file());
            (metadata.dev(), metadata.ino(), metadata.nlink())
        };
        let original_identity = identity("first.txt");
        let store = Store::start(&fixture.0.join("database")).unwrap();
        let persistence = Ok(store.clone());
        let device = DeviceState::default();
        device.page_ready();
        let Selection::Selected { scope } = device
            .finish_picker(device.begin_picker().unwrap(), Some(workspace.clone()))
            .unwrap()
        else {
            panic!("fixture scope was not selected")
        };
        let scan = |request| {
            device
                .discover_and_reconcile(
                    device
                        .start(&scope.scope_id.to_string(), request, None)
                        .unwrap()
                        .unwrap(),
                    Some(&persistence),
                )
                .unwrap()
                .generation
                .unwrap()
        };
        let binding = Binding {
            scope_id: scope.scope_id,
            listing_generation: scan(1),
        };
        let lease = Arc::new(
            device
                .mutation_lease(binding.scope_id, binding.listing_generation)
                .unwrap(),
        );
        lease.supported().unwrap();
        if nested {
            assert_eq!(
                lease.mkdir("Projects", &vec![], || false),
                Err(DeviceError::Cancelled)
            );
            assert!(!workspace.join("Projects").exists());
        }
        let observed = lease
            .observe("first.txt", &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let workspace_id = lease.workspace.clone();
        let (file, version, scan_id): (String, String, i64) =
            tauri::async_runtime::block_on(store.read(|db| {
                Ok(db.query_row(
                    "SELECT f.id,v.id,s.scan_id FROM files f JOIN file_versions v ON v.file_id=f.id
                JOIN discovery_run_files s ON s.file_version_id=v.id",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?)
            }))
            .unwrap();
        let plan_id = Uuid::new_v4();
        let validation = Uuid::new_v4();
        let encoded: String = observed
            .digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let top = Uuid::new_v4();
        let child = Uuid::new_v4();
        let folders = if nested {
            json!([
                {"folderId":top,"parentId":null,"segment":"Projects","kind":"create","expectedDirectory":{"kind":"missing"}},
                {"folderId":child,"parentId":top,"segment":"Reports","kind":"create","expectedDirectory":{"kind":"missing"}}
            ])
        } else {
            json!([])
        };
        let target = if nested {
            "Projects/Reports/second.txt"
        } else {
            "second.txt"
        };
        let plan:ApprovedOrganizationPlanV1=serde_json::from_value(json!({
            "version":1,"workspaceId":workspace_id,"scanId":scan_id,"planId":plan_id,"editRevision":0,
            "validationSchema":1,"validationId":validation,"folders":folders,
            "operations":[{"fileId":file,"versionId":version,"sourceSha256":encoded,
                "destinationFolderId":nested.then_some(child),"targetName":"second.txt","expectTargetMissing":true}]
        })).unwrap();
        let (payload, digest) = plan.canonical().unwrap();
        let file_copy = file.clone();
        let semantic_receipt = Uuid::new_v4();
        tauri::async_runtime::block_on(store.write(move |db| {
            db.execute("UPDATE file_versions SET source_sha256=?1 WHERE id=?2",params![observed.digest.as_slice(),version])?;
            db.execute("INSERT INTO analysis_profiles VALUES ('fixture-profile','meta','fixture','v1',1)", [])?;
            db.execute("INSERT INTO analysis_runs(id,workspace_id,profile_id,process_id,state,budget_nanos,requested_image_mode,started_at,finished_at)
              VALUES ('analysis',?1,'fixture-profile','fixture','completed',5000000,'prepared',1,2)",[&workspace_id])?;
            db.execute("INSERT INTO analysis_run_items(id,run_id,file_version_id,ordinal,representation,state)
              VALUES ('item','analysis',?1,0,'standard','succeeded')",[&version])?;
            db.execute("INSERT INTO inference_attempts(id,run_item_id,attempt_no,transport_state,accounting_state,reserve_nanos,
                input_tokens,output_tokens,estimated_nanos,pricing_revision,reserved_at)
              VALUES ('attempt','item',1,'reply','reconciled',1,1,1,1,'fixture',1)",[])?;
            db.execute("INSERT INTO analysis_results VALUES (?1,?2,'fixture-profile','standard','attempt',
                'published','text','{}','{}',1,2)", params![semantic_receipt.to_string(),version])?;
            db.execute("INSERT INTO organization_runs(id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at,finished_at)
             VALUES ('proposal',?1,?2,'fixture','completed',1,'{}',1,1)",params![workspace_id,scan_id])?;
            db.execute("INSERT INTO organization_plans(id,run_id,completeness,created_at) VALUES (?1,'proposal','complete',1)",[plan_id.to_string()])?;
            if !fresh {
            db.execute("INSERT INTO organization_validations VALUES (?1,?2,0,1,1,?3,'clear',?4)",
             params![validation.to_string(),plan_id.to_string(),digest.as_slice(),payload.to_string()])?;
            db.execute("UPDATE organization_plans SET approved_at=1,approval_sha256=?2,approval_json=?3,validation_id=?4 WHERE id=?1",
             params![plan_id.to_string(),digest.as_slice(),payload.to_string(),validation.to_string()])?;
            }
            db.execute("INSERT INTO organization_members(run_id,ordinal,alias,file_id,file_version_id,display_name,disposition)
             VALUES ('proposal',0,'f',?1,?2,'first.txt','eligible')", params![file_copy,version])?;
            if fresh {
                db.execute("UPDATE organization_members SET analysis_result_id=?1,result_id_at_capture=?1,source_sha256=?2 WHERE run_id='proposal'",
                    params![semantic_receipt.to_string(),observed.digest.as_slice()])?;
            }
            db.execute("INSERT INTO organization_items(plan_id,run_id,member_ordinal,disposition,decision)
             VALUES (?1,'proposal',0,'place','accepted')",[plan_id.to_string()])?;
            if fresh {
                db.execute("UPDATE organization_items SET edited_stem='second', use_stem=1 WHERE plan_id=?1",[plan_id.to_string()])?;
            }
            Ok(())
        })).unwrap();

        if interrupt_folder {
            tauri::async_runtime::block_on(async {
                let run = Uuid::new_v4();
                let action = Action::Apply {
                    plan_id,
                    edit_revision: 0,
                };
                let batch = store
                    .execution_batch(lease.workspace.clone(), action)
                    .await
                    .unwrap();
                let request = Request {
                    binding,
                    action,
                    request_id: Uuid::new_v4(),
                };
                store
                    .admit_execution(run, lease.workspace.clone(), request, &batch, [0; 32])
                    .await
                    .unwrap();
                let first = batch.folders[0].clone();
                store
                    .arm_directory(run, first.clone(), 10000, vec![])
                    .await
                    .unwrap();
                lease.mkdir(&first.path, &vec![], || true).unwrap();
                store
                    .finish_execution(run, "interrupted", Some("processExit"))
                    .await
                    .unwrap();
            });
            drop(lease);
            scan(2);
            scan(3);
            let state:(String,Option<Vec<u8>>)=tauri::async_runtime::block_on(store.read(|db|{
                Ok(db.query_row("SELECT state, created_directory_key FROM filesystem_steps WHERE kind='mkdir'",[],|r|Ok((r.get(0)?,r.get(1)?)))?)
            })).unwrap();
            assert_eq!(state, ("needsReview".into(), None));
            assert!(workspace.join("Projects").is_dir());
            assert!(!workspace.join("Projects/Reports").exists());
            assert!(workspace.join("first.txt").exists());
            return;
        }

        let apply = Uuid::new_v4();
        let execute = |lease: &Arc<mutation::Lease>, run, binding, action, interrupt: bool| {
            tauri::async_runtime::block_on(async {
                let request = Request {
                    binding,
                    action,
                    request_id: Uuid::new_v4(),
                };
                if !interrupt {
                    assert_eq!(
                        crate::commands::execution::execute_fixture(&store, lease, run, request)
                            .await
                            .unwrap(),
                        "completed"
                    );
                    return;
                }
                let batch = store
                    .execution_batch(lease.workspace.clone(), action)
                    .await
                    .unwrap();
                assert_eq!(batch.moves.len(), 1);
                let ids = store
                    .admit_execution(run, lease.workspace.clone(), request, &batch, [0; 32])
                    .await
                    .unwrap();
                let [step] = ids.as_slice() else {
                    panic!("expected one step")
                };
                let item = batch.moves.into_iter().next().unwrap();
                let intent = (*step, item.from_parents.clone(), item.to_parents.clone());
                assert!(
                    store
                        .arm_moves(vec![intent.clone(), intent.clone()])
                        .await
                        .is_err()
                );
                store
                    .arm_moves(vec![(
                        *step,
                        item.from_parents.clone(),
                        item.to_parents.clone(),
                    )])
                    .await
                    .unwrap();
                lease.invalidate_listing().unwrap();
                lease
                    .rename_bound(
                        &item.from,
                        &item.to,
                        &item.object,
                        &item.stamp,
                        &item.digest,
                        &AtomicBool::new(false),
                        &item.from_parents,
                        &item.to_parents,
                        || true,
                    )
                    .unwrap();
                store
                    .finish_execution(run, "interrupted", Some("processExit"))
                    .await
                    .unwrap();
            })
        };
        if fresh {
            let request = Request {
                binding,
                request_id: Uuid::new_v4(),
                action: Action::Apply {
                    plan_id,
                    edit_revision: 0,
                },
            };
            std::fs::write(workspace.join(target), b"existing target").unwrap();
            let (result, issues) = tauri::async_runtime::block_on(
                crate::commands::execution::finalize_fixture(&store, &lease, request),
            );
            assert_eq!(result, Err("validationFailed"));
            assert_eq!(issues[0].file, file);
            assert_eq!(issues[0].reason, "destinationConflict");
            assert!(workspace.join("first.txt").exists());
            assert_eq!(
                std::fs::read(workspace.join(target)).unwrap(),
                b"existing target"
            );
            let saved = tauri::async_runtime::block_on(
                store.read_organization(lease.workspace.clone(), Some(plan_id)),
            )
            .unwrap()
            .unwrap();
            assert_eq!(saved["approved"], false);
            std::fs::remove_file(workspace.join(target)).unwrap();
            assert!(device.mutation_read_lease().is_err());
            assert_eq!(
                tauri::async_runtime::block_on(crate::commands::execution::finalize_fixture(
                    &store,
                    &lease,
                    Request {
                        action: Action::Apply {
                            plan_id,
                            edit_revision: 1
                        },
                        ..request
                    }
                ))
                .0,
                Err("approvalChanged")
            );
        }
        execute(
            &lease,
            apply,
            binding,
            Action::Apply {
                plan_id,
                edit_revision: 0,
            },
            false,
        );
        assert!(!workspace.join("first.txt").exists());
        assert_eq!(
            std::fs::read(workspace.join(target)).unwrap(),
            b"synthetic test content"
        );
        assert_eq!(identity(target), original_identity);
        let parent_proofs = if nested {
            lease.parents(&["Projects", "Reports"]).unwrap()
        } else {
            Vec::new()
        };
        let current = lease
            .observe_bound(target, &parent_proofs, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(
            lease.rename_bound(
                target,
                "first.txt",
                &current.object,
                &current.stamp,
                &current.digest,
                &AtomicBool::new(false),
                &parent_proofs,
                &Vec::new(),
                || false
            ),
            Err(DeviceError::Cancelled)
        );
        assert!(!workspace.join("first.txt").exists());
        let candidate = tauri::async_runtime::block_on(
            store.lookup(crate::persistence::results::Lookup {
                workspace: device
                    .catalog_workspace(&scope.scope_id.to_string())
                    .unwrap(),
                object: current.object,
                stamp: current.stamp,
                image_representation: "preparedImage",
                provider: "meta",
                model: "fixture",
                schema: "v1",
                pipeline: 1,
                receipt: None,
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(candidate.receipt, semantic_receipt);
        assert_eq!(candidate.digest, current.digest);
        drop(lease);
        if nested {
            // A newly opened app device state has no listing or retained handles.
            let reopened = DeviceState::default();
            reopened.page_ready();
            let Selection::Selected { scope } = reopened
                .finish_picker(reopened.begin_picker().unwrap(), Some(workspace.clone()))
                .unwrap()
            else {
                panic!("fixture workspace was not reopened")
            };
            let key = scope.scope_id.to_string();
            let generation = reopened
                .discover_and_reconcile(
                    reopened.start(&key, 1, None).unwrap().unwrap(),
                    Some(&persistence),
                )
                .unwrap()
                .generation
                .unwrap();
            let files = reopened.listing_files(scope.scope_id, generation).unwrap();
            assert_eq!(files.len(), 1);
            let resource = reopened.catalog_resource(&key, files[0]).unwrap();
            assert_eq!(resource.relative_parents(), ["Projects", "Reports"]);
            assert_eq!(resource.digest().unwrap(), candidate.digest);
        }
        let binding = Binding {
            listing_generation: scan(2),
            ..binding
        };
        let listed = device
            .listing_files(binding.scope_id, binding.listing_generation)
            .unwrap();
        assert_eq!(listed.len(), 1);
        let resource = device
            .catalog_resource(&binding.scope_id.to_string(), listed[0])
            .unwrap();
        assert_eq!(resource.digest().unwrap(), candidate.digest);
        let lease = Arc::new(
            device
                .mutation_lease(binding.scope_id, binding.listing_generation)
                .unwrap(),
        );
        if nested {
            assert_eq!(resource.relative_parents(), ["Projects", "Reports"]);
            let outside = fixture.0.join("unrelated");
            std::fs::create_dir(&outside).unwrap();
            std::fs::write(outside.join("second.txt"), b"unrelated bytes").unwrap();
            let original = workspace.join("Projects/Reports");
            let saved = workspace.join("Projects/Saved");
            std::fs::rename(&original, &saved).unwrap();
            std::os::unix::fs::symlink(&outside, &original).unwrap();
            assert!(resource.digest().is_err());
            assert!(
                lease
                    .rename_bound(
                        target,
                        "first.txt",
                        &resource.object,
                        &resource.stamp,
                        &candidate.digest,
                        &AtomicBool::new(false),
                        &parent_proofs,
                        &Vec::new(),
                        || true
                    )
                    .is_err()
            );
            assert_eq!(
                std::fs::read(outside.join("second.txt")).unwrap(),
                b"unrelated bytes"
            );
            std::fs::remove_file(&original).unwrap();
            std::fs::rename(&saved, &original).unwrap();
        }
        execute(
            &lease,
            Uuid::new_v4(),
            binding,
            Action::Undo {
                apply_run_id: apply,
            },
            interrupt_undo,
        );
        drop(lease);
        assert_eq!(
            std::fs::read(workspace.join("first.txt")).unwrap(),
            b"synthetic test content"
        );
        assert_eq!(identity("first.txt"), original_identity);
        assert!(!workspace.join(target).exists());
        if interrupt_undo {
            scan(3);
            scan(4);
        }

        let (stored_file,revisions,steps):(String,i64,i64)=tauri::async_runtime::block_on(store.read(|db| {
            Ok(db.query_row("SELECT id,(SELECT count(*) FROM file_versions),(SELECT count(*) FROM filesystem_steps WHERE state='done' AND kind='move') FROM files",
                [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
        })).unwrap();
        assert_eq!((stored_file, revisions, steps), (file, 3, 2));
        tauri::async_runtime::block_on(store.read(|db| {
            let result: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
            assert_eq!(result, "ok");
            let mut statement = db.prepare("PRAGMA foreign_key_check")?;
            assert!(statement.query([])?.next()?.is_none());
            Ok(())
        }))
        .unwrap();
        if nested {
            assert!(workspace.join("Projects/Reports").is_dir());
            let created =
                tauri::async_runtime::block_on(store.organization_created_folders(plan_id))
                    .unwrap();
            assert_eq!(created.get(&child.to_string()), parent_proofs.last());
            assert!(created.contains_key(&top.to_string()));
        }
    }
}
