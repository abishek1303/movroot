use super::{DeviceError, Root};
use serde::Serialize;
use std::{
    ffi::OsString,
    sync::atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

#[cfg(test)]
pub(super) const TEST_SCALE: usize = 10_000;
pub(super) const PAGE_SIZE: usize = 256;

pub(super) enum Entry {
    File {
        name: OsString,
        size: Option<u64>,
        identity: super::Identity,
        hidden: bool,
    },
    Directory {
        name: OsString,
        opaque: bool,
        hidden: bool,
    },
    Skipped,
    Unavailable,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMetadata {
    pub(super) file_id: Uuid,
    display_name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parent_path: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extension: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_bytes: Option<u64>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DirectoryMetadata {
    pub id: Uuid,
    parent_id: Option<Uuid>,
    name: String,
    selectable: bool,
    #[serde(skip)]
    pub(super) path: Vec<String>,
    #[serde(skip)]
    pub(super) proofs: super::mutation::Parents,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanStatus {
    Complete,
    Partial,
    #[allow(dead_code)]
    Truncated,
    Cancelled,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub(super) status: ScanStatus,
    pub(super) files: Vec<FileMetadata>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) directories: Vec<DirectoryMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) generation: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) file_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) streamed_directory_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) eligible_file_count: Option<usize>,
    examined: usize,
    unavailable: usize,
    #[serde(skip)]
    missing_tracked: Vec<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) persistence: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryBatch {
    files: Vec<FileMetadata>,
    directories: Vec<DirectoryMetadata>,
}

struct ScanProgress<'a> {
    publish: Option<&'a mut dyn FnMut(DiscoveryBatch)>,
    file_cursor: usize,
    directory_cursor: usize,
    last: std::time::Instant,
}

impl ScanProgress<'_> {
    fn flush(
        &mut self,
        entries: &[(FileMetadata, Resource)],
        directories: &[DirectoryMetadata],
        force: bool,
    ) {
        let Some(publish) = self.publish.as_mut() else {
            return;
        };
        let available =
            entries.len() - self.file_cursor + directories.len() - self.directory_cursor;
        if available == 0
            || (!force && available < PAGE_SIZE && self.last.elapsed().as_millis() < 48)
        {
            return;
        }
        // Parents enter the directory list before any of their children.
        let end_directory = directories.len().min(self.directory_cursor + PAGE_SIZE);
        let remaining = PAGE_SIZE - (end_directory - self.directory_cursor);
        let end_file = entries.len().min(self.file_cursor + remaining);
        publish(DiscoveryBatch {
            directories: directories[self.directory_cursor..end_directory].to_vec(),
            files: entries[self.file_cursor..end_file]
                .iter()
                .map(|(file, _)| file.clone())
                .collect(),
        });
        self.directory_cursor = end_directory;
        self.file_cursor = end_file;
        self.last = std::time::Instant::now();
    }
}

#[derive(Clone)]
pub(super) struct Resource {
    pub id: Uuid,
    pub name: OsString,
    pub identity: super::Identity,
    pub size: Option<u64>,
    pub parents: Vec<String>,
    pub parent_proofs: super::mutation::Parents,
}

impl Discovery {
    pub fn cancelled() -> Self {
        Self {
            status: ScanStatus::Cancelled,
            files: Vec::new(),
            directories: Vec::new(),
            generation: None,
            workspace_id: None,
            next_offset: None,
            file_count: None,
            streamed_directory_count: None,
            eligible_file_count: None,
            examined: 0,
            unavailable: 0,
            missing_tracked: Vec::new(),
            persistence: None,
        }
    }
}

fn opaque_name(name: &str) -> bool {
    name == ".git"
        || ["app", "bundle", "framework", "pkg"].iter().any(|suffix| {
            std::path::Path::new(name)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
        })
}

pub(super) fn discovery_parent(
    root: &Root,
    path: &[String],
    proofs: &[Vec<u8>],
) -> Result<Root, DeviceError> {
    if path.len() != proofs.len() || path.len() > 32 {
        return Err(DeviceError::ResourceChanged);
    }
    let mut parent: Option<Root> = None;
    for (name, proof) in path.iter().zip(proofs) {
        let current = parent.as_ref().unwrap_or(root);
        if excluded_directory(current, name) {
            return Err(DeviceError::ExcludedResource);
        }
        if name.len() > 96
            || !crate::organization::model::valid_component(name)
            || opaque_name(name)
        {
            return Err(DeviceError::InvalidRequest);
        }
        let child = current.discovery_child(name)?;
        if child.hidden()? {
            return Err(DeviceError::ExcludedResource);
        }
        if child.persistent_key()? != *proof {
            return Err(DeviceError::ResourceChanged);
        }
        parent = Some(child);
    }
    parent.ok_or(DeviceError::UnknownFile)
}

pub(super) fn dot_name(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

pub(super) fn dot_path(path: &std::path::Path) -> bool {
    path.components()
        .any(|part| matches!(part, std::path::Component::Normal(name) if dot_name(name)))
}

fn excluded_file(name: &std::ffi::OsStr) -> bool {
    dot_name(name)
        || name.to_str().is_some_and(|name| {
            ["Thumbs.db", "ehthumbs.db", "Desktop.ini", "Icon\r"]
                .iter()
                .any(|ignored| name.eq_ignore_ascii_case(ignored))
        })
}

// These names identify generated or system-managed directories. The selected
// root itself is always scanned, and generic names such as build and dist
// remain eligible. A target directory needs a sibling Rust manifest.
fn excluded_directory(directory: &Root, name: &str) -> bool {
    name.starts_with('.')
        || [
            "node_modules",
            "__pycache__",
            "$RECYCLE.BIN",
            "System Volume Information",
        ]
        .iter()
        .any(|ignored| name.eq_ignore_ascii_case(ignored))
        || (name.eq_ignore_ascii_case("target")
            && directory
                .mutation_resource("Cargo.toml")
                .is_ok_and(|file| file.is_some()))
}

pub(super) fn eligible_parent(
    root: &Root,
    parents: &[String],
    proofs: &[Vec<u8>],
    name: &std::ffi::OsStr,
) -> Result<Option<Root>, DeviceError> {
    if excluded_file(name) || root.hidden()? {
        return Err(DeviceError::ExcludedResource);
    }
    let parent = if parents.is_empty() && proofs.is_empty() {
        None
    } else {
        Some(discovery_parent(root, parents, proofs)?)
    };
    if parent.as_ref().unwrap_or(root).file_hidden(name)? {
        return Err(DeviceError::ExcludedResource);
    }
    Ok(parent)
}

pub(super) fn check_file(root: &Root, file: &Resource) -> Result<(), DeviceError> {
    eligible_parent(root, &file.parents, &file.parent_proofs, &file.name).map(|_| ())
}

pub(super) fn scan(
    root: &Root,
    cancelled: &AtomicBool,
    tracked: Vec<crate::persistence::catalog::Tracked>,
    progress: Option<&mut dyn FnMut(DiscoveryBatch)>,
) -> Result<(Discovery, Vec<Resource>), DeviceError> {
    let mut result = Discovery {
        status: ScanStatus::Complete,
        files: Vec::new(),
        directories: Vec::new(),
        generation: None,
        workspace_id: None,
        next_offset: None,
        file_count: None,
        streamed_directory_count: None,
        eligible_file_count: None,
        examined: 0,
        unavailable: 0,
        missing_tracked: Vec::new(),
        persistence: None,
    };
    let mut entries = Vec::new();
    let mut progress = ScanProgress {
        publish: progress,
        file_cursor: 0,
        directory_cursor: 0,
        last: std::time::Instant::now(),
    };

    if root.hidden()? {
        result
            .missing_tracked
            .extend(tracked.into_iter().map(|item| item.object));
        return Ok((result, Vec::new()));
    }
    let root_id = Uuid::new_v4();
    result.directories.push(DirectoryMetadata {
        id: root_id,
        parent_id: None,
        name: String::from("Workspace"),
        selectable: true,
        path: Vec::new(),
        proofs: Vec::new(),
    });
    progress.flush(&entries, &result.directories, true);
    let mut pending = vec![(root_id, Vec::<String>::new(), Vec::new())];
    let tracked_parents: std::collections::HashSet<_> =
        tracked.iter().map(|item| item.parents.as_slice()).collect();
    let mut inspected = std::collections::HashMap::new();
    let mut omitted = std::collections::HashSet::new();
    let mut omitted_proofs = std::collections::HashSet::new();
    while let Some((id, parents, proofs)) = pending.pop() {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let pinned = if parents.is_empty() {
            None
        } else {
            match discovery_parent(root, &parents, &proofs) {
                Ok(parent) => Some(parent),
                Err(DeviceError::ExcludedResource) => {
                    omitted.insert(parents);
                    continue;
                }
                Err(_) => {
                    result.unavailable += 1;
                    continue;
                }
            }
        };
        let directory = pinned.as_ref().unwrap_or(root);
        let records_absence = tracked_parents.contains(parents.as_slice());
        let mut seen_objects = std::collections::HashSet::new();
        let mut finished = true;
        let visited = directory.visit(&mut || !cancelled.load(Ordering::Acquire), &mut |entry| {
            result.examined += 1;
            match entry {
                Entry::File {
                    name,
                    size,
                    identity,
                    hidden,
                } => {
                    if hidden || excluded_file(&name) {
                        result.missing_tracked.push(super::catalog_keys(identity).0);
                        return true;
                    }
                    if records_absence {
                        seen_objects.insert(super::catalog_keys(identity).0);
                    }
                    let resource = Resource {
                        id: Uuid::new_v4(),
                        name,
                        identity,
                        size,
                        parents: parents.clone(),
                        parent_proofs: proofs.clone(),
                    };
                    let mut metadata = describe(&resource);
                    metadata.parent_id = Some(id);
                    entries.push((metadata, resource));
                }
                Entry::Directory {
                    name,
                    opaque,
                    hidden,
                } => {
                    if let Some(name) = name
                        .to_str()
                        .filter(|name| hidden || excluded_directory(directory, name))
                    {
                        let mut path = parents.clone();
                        path.push(name.to_owned());
                        omitted.insert(path);
                        if let Ok(proof) = directory
                            .discovery_child(name)
                            .and_then(|root| root.persistent_key())
                        {
                            omitted_proofs.insert(proof);
                        }
                        return true;
                    }
                    if hidden || dot_name(&name) {
                        return true;
                    }
                    let child_id = Uuid::new_v4();
                    let label = super::display_label(&name, "Unnamed folder");
                    let child = name
                        .to_str()
                        .filter(|name| {
                            !opaque
                                && name.len() <= 96
                                && crate::organization::model::valid_component(name)
                                && parents.len() < 32
                                && !opaque_name(name)
                        })
                        .and_then(|name| {
                            directory
                                .discovery_child(name)
                                .ok()
                                .and_then(|root| root.persistent_key().ok())
                                .map(|key| (name, key))
                        });
                    let selectable = child.is_some();
                    let mut child_path = parents.clone();
                    if let Some((name, _)) = &child {
                        child_path.push((*name).to_owned());
                    } else {
                        child_path.clear();
                    }
                    let mut ancestry = proofs.clone();
                    if let Some((_, key)) = &child {
                        ancestry.push(key.clone());
                    }
                    result.directories.push(DirectoryMetadata {
                        id: child_id,
                        parent_id: Some(id),
                        name: label,
                        selectable,
                        path: child_path,
                        proofs: ancestry.clone(),
                    });
                    if let Some((name, _)) = child {
                        let mut path = parents.clone();
                        path.push(name.to_owned());
                        pending.push((child_id, path, ancestry));
                    } else {
                        result.unavailable += 1;
                    }
                }
                Entry::Unavailable => {
                    finished = false;
                    result.unavailable += 1;
                }
                Entry::Skipped => {}
            }
            progress.flush(&entries, &result.directories, false);
            true
        });
        if let Err(error) = visited {
            if parents.is_empty() {
                return Err(error);
            }
            result.unavailable += 1;
        } else if records_absence && finished && !cancelled.load(Ordering::Acquire) {
            inspected.insert(parents.clone(), (proofs.clone(), seen_objects));
        }
    }
    if cancelled.load(Ordering::Acquire) {
        return Ok((Discovery::cancelled(), Vec::new()));
    }
    progress.flush(&entries, &result.directories, true);
    let observed = if tracked.is_empty() {
        std::collections::HashSet::new()
    } else {
        let keys: std::collections::HashSet<_> =
            tracked.iter().map(|item| item.object.as_slice()).collect();
        entries
            .iter()
            .filter_map(|(_, resource)| {
                let key = super::catalog_keys(resource.identity).0;
                keys.contains(key.as_slice()).then_some(key)
            })
            .collect()
    };
    // Tracked locations still require explicit evidence when their directory was
    // not fully walked, such as a directory beyond the current scan boundary.
    for item in tracked {
        if observed.contains(&item.object) {
            continue;
        }
        if (1..=item.parents.len()).any(|depth| omitted.contains(&item.parents[..depth]))
            || item
                .proofs
                .iter()
                .any(|proof| omitted_proofs.contains(proof))
        {
            result.missing_tracked.push(item.object);
            continue;
        }
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let covered = matches!(result.status, ScanStatus::Complete)
            && result.unavailable == 0
            && inspected
                .get(&item.parents)
                .is_some_and(|(proofs, objects)| {
                    proofs == &item.proofs && !objects.contains(&item.object)
                });
        if covered {
            // Prove that the same directory is still linked under the scoped root.
            if super::mutation::tracked_parent(root, &item.parents, &item.proofs).is_ok() {
                result.missing_tracked.push(item.object);
            }
        } else if !inspected.contains_key(&item.parents)
            && item.parents.iter().all(|name| !opaque_name(name))
            && let Ok(parent) = super::mutation::tracked_parent(root, &item.parents, &item.proofs)
        {
            result.examined += 1;
            match parent.mutation_resource(&item.leaf) {
                Ok(None) => result.missing_tracked.push(item.object),
                Ok(Some(resource)) if super::catalog_keys(resource.identity).0 != item.object => {
                    result.missing_tracked.push(item.object)
                }
                _ => {}
            }
        }
    }

    if cancelled.load(Ordering::Acquire) {
        return Ok((Discovery::cancelled(), Vec::new()));
    }
    if matches!(result.status, ScanStatus::Complete) && result.unavailable != 0 {
        result.status = ScanStatus::Partial;
    }
    if entries
        .iter()
        .any(|(_, resource)| !resource.parents.is_empty())
    {
        let mut unique = std::collections::HashSet::with_capacity(entries.len());
        let mut duplicate = std::collections::HashSet::new();
        for (_, resource) in &entries {
            let object = super::catalog_keys(resource.identity).0;
            if !unique.insert(object.clone()) {
                duplicate.insert(object);
            }
        }
        if !duplicate.is_empty() {
            result.missing_tracked.clear();
            entries.retain(|(_, resource)| {
                !duplicate.contains(&super::catalog_keys(resource.identity).0)
            });
            if matches!(result.status, ScanStatus::Complete) {
                result.status = ScanStatus::Partial;
            }
        }
    }
    entries.sort_by(|(left, left_resource), (right, right_resource)| {
        left.display_name
            .cmp(&right.display_name)
            .then_with(|| left_resource.name.cmp(&right_resource.name))
    });
    let (files, resources) = entries.into_iter().unzip();
    result.files = files;
    Ok((result, resources))
}

pub(super) fn scan_picked(
    root: &Root,
    files: &[Resource],
    cancel: &AtomicBool,
) -> (Discovery, Vec<Resource>) {
    // A file grant may update selected observations, but cannot attest absence
    // or perform workspace recovery for any sibling.
    let mut result = Discovery::cancelled();
    result.status = ScanStatus::Partial;
    let mut resources = Vec::new();
    for file in files {
        if cancel.load(Ordering::Acquire) {
            return (Discovery::cancelled(), Vec::new());
        }
        result.examined += 1;
        match check_file(root, file) {
            Ok(()) => {}
            Err(DeviceError::ExcludedResource) => {
                result
                    .missing_tracked
                    .push(super::catalog_keys(file.identity).0);
                continue;
            }
            Err(_) => {
                result.unavailable += 1;
                continue;
            }
        }
        if root.open_file(file).is_ok() {
            result.files.push(describe(file));
            resources.push(file.clone());
        } else {
            result.unavailable += 1;
        }
    }
    (result, resources)
}

fn describe(resource: &Resource) -> FileMetadata {
    let display_name = super::display_label(&resource.name, "Unnamed file");
    let extension = std::path::Path::new(&display_name)
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty() && value.len() <= 32)
        .map(str::to_owned);
    FileMetadata {
        file_id: resource.id,
        display_name,
        extension,
        parent_path: resource.parents.clone(),
        parent_id: None,
        size_bytes: resource.size.filter(|size| *size <= 9_007_199_254_740_991),
    }
}

impl Discovery {
    pub(super) fn catalog_scan(
        &self,
        started_at: i64,
        root_key: Vec<u8>,
        label: String,
        resources: &[Resource],
    ) -> Option<crate::persistence::catalog::Scan> {
        use crate::persistence::catalog::{Observation, Scan};
        let status = match self.status {
            ScanStatus::Complete => "complete",
            ScanStatus::Partial => "partial",
            ScanStatus::Truncated => "truncated",
            ScanStatus::Cancelled => return None,
        };
        let files = self
            .files
            .iter()
            .zip(resources)
            .map(|(file, resource)| {
                #[cfg(target_os = "macos")]
                let (object_key, stamp) = super::macos::catalog_keys(resource.identity);
                #[cfg(windows)]
                let (object_key, stamp) = super::windows::catalog_keys(resource.identity);
                #[cfg(not(any(target_os = "macos", windows)))]
                let (object_key, stamp) = (Vec::new(), Vec::new());
                #[cfg(windows)]
                let name_key = {
                    use std::os::windows::ffi::OsStrExt;
                    resource
                        .name
                        .encode_wide()
                        .flat_map(u16::to_le_bytes)
                        .collect()
                };
                #[cfg(not(windows))]
                let name_key = resource.name.as_encoded_bytes().to_vec();
                let preparation_suffix = std::path::Path::new(&resource.name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                Observation {
                    object_key,
                    stamp,
                    name_key,
                    preparation_suffix,
                    display_name: file.display_name.clone(),
                    extension: file.extension.clone(),
                    size: file.size_bytes.and_then(|size| size.try_into().ok()),
                    parents: resource.parents.clone(),
                    parent_proofs: resource.parent_proofs.clone(),
                    exact_leaf: resource.name.to_str().map(str::to_owned),
                }
            })
            .collect();
        Some(Scan {
            started_at,
            examined: self.examined,
            unavailable: self.unavailable,
            root_key,
            label,
            status,
            files,
            missing_tracked: self.missing_tracked.clone(),
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListingPage {
    pub(super) files: Vec<FileMetadata>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) directories: Vec<DirectoryMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) next_offset: Option<usize>,
}

impl ListingPage {
    pub(super) fn new(
        files: &[FileMetadata],
        directories: &[DirectoryMetadata],
        offset: usize,
    ) -> Self {
        let count = files.len() + directories.len();
        let end = (offset + PAGE_SIZE).min(count);
        Self {
            files: files[offset.min(files.len())..end.min(files.len())].to_vec(),
            directories: directories
                [offset.saturating_sub(files.len())..end.saturating_sub(files.len())]
                .to_vec(),
            next_offset: (end < count).then_some(end),
        }
    }
}
