use super::{DeviceError, Root};
use serde::Serialize;
use std::{
    ffi::OsString,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) const MAX_FILES: usize = 10_000;
const MAX_EXAMINED: usize = 40_000;
pub(super) const PAGE_SIZE: usize = 256;

pub(super) enum Entry {
    File {
        name: OsString,
        size: Option<u64>,
        identity: super::Identity,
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
    extension: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_bytes: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanStatus {
    Complete,
    Partial,
    Truncated,
    Cancelled,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    status: ScanStatus,
    pub(super) files: Vec<FileMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) generation: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) next_offset: Option<usize>,
    examined: usize,
    unavailable: usize,
    #[serde(skip)]
    missing_tracked: Vec<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) persistence: Option<&'static str>,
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
            generation: None,
            workspace_id: None,
            next_offset: None,
            examined: 0,
            unavailable: 0,
            missing_tracked: Vec::new(),
            persistence: None,
        }
    }
}

pub(super) fn scan(
    root: &Root,
    cancelled: &AtomicBool,
    tracked: Vec<crate::persistence::catalog::Tracked>,
) -> Result<(Discovery, Vec<Resource>), DeviceError> {
    let started = Instant::now();
    let mut result = Discovery {
        status: ScanStatus::Complete,
        files: Vec::new(),
        generation: None,
        workspace_id: None,
        next_offset: None,
        examined: 0,
        unavailable: 0,
        missing_tracked: Vec::new(),
        persistence: None,
    };
    let mut entries = Vec::new();

    if tracked.len() > MAX_FILES {
        result.status = ScanStatus::Truncated;
    }
    for item in tracked.into_iter().take(MAX_FILES) {
        if cancelled.load(Ordering::Acquire) || started.elapsed() >= Duration::from_secs(10) {
            result.status = ScanStatus::Truncated;
            break;
        }
        result.examined += 1;
        let parent = super::mutation::tracked_parent(root, &item.parents, &item.proofs);
        let child = parent.and_then(|parent| parent.mutation_resource(&item.leaf));
        match child {
            Ok(Some(mut resource)) if super::catalog_keys(resource.identity).0 == item.object => {
                resource.id = Uuid::new_v4();
                resource.parents = item.parents;
                resource.parent_proofs = item.proofs;
                let metadata = describe(&resource);
                entries.push((metadata, resource));
            }
            Ok(None) | Ok(Some(_)) => result.missing_tracked.push(item.object),
            Err(_) => result.unavailable += 1,
        }
    }
    root.visit(
        &mut || !cancelled.load(Ordering::Acquire) && started.elapsed() < Duration::from_secs(10),
        &mut |entry| {
            if result.examined == MAX_EXAMINED {
                result.status = ScanStatus::Truncated;
                return false;
            }
            result.examined += 1;
            match entry {
                Entry::File {
                    name,
                    size,
                    identity,
                } => {
                    if entries.len() == MAX_FILES {
                        result.status = ScanStatus::Truncated;
                        return false;
                    }
                    let resource = Resource {
                        id: Uuid::new_v4(),
                        name,
                        identity,
                        size,
                        parents: Vec::new(),
                        parent_proofs: Vec::new(),
                    };
                    entries.push((describe(&resource), resource));
                }
                Entry::Unavailable => result.unavailable += 1,
                Entry::Skipped => {}
            }
            true
        },
    )?;

    if cancelled.load(Ordering::Acquire) {
        return Ok((Discovery::cancelled(), Vec::new()));
    }
    if started.elapsed() >= Duration::from_secs(10) {
        result.status = ScanStatus::Truncated;
    } else if matches!(result.status, ScanStatus::Complete) && result.unavailable != 0 {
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
    files: Vec<FileMetadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) next_offset: Option<usize>,
}

impl ListingPage {
    pub(super) fn new(files: &[FileMetadata], offset: usize) -> Self {
        let end = (offset + PAGE_SIZE).min(files.len());
        Self {
            files: files[offset..end].to_vec(),
            next_offset: (end < files.len()).then_some(end),
        }
    }
}
