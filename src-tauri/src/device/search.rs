use super::{DeviceError, DeviceState, Grant, Resource, Root, catalog_keys, read};
use crate::persistence::search::Evidence;
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Instant};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Action {
    Preview,
    Open,
    Reveal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Access {
    Verified,
    Indexed,
    Changed,
}

struct Checked {
    parent: Option<Root>,
    resource: Resource,
}

fn leaf(item: &Evidence) -> Result<String, DeviceError> {
    file_leaf(&item.name_key)
}

pub(crate) fn file_leaf(name_key: &[u8]) -> Result<String, DeviceError> {
    #[cfg(not(windows))]
    let name = String::from_utf8(name_key.to_vec()).ok();
    #[cfg(windows)]
    let name = name_key
        .len()
        .is_multiple_of(2)
        .then(|| {
            name_key
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>()
        })
        .and_then(|words| String::from_utf16(&words).ok());
    name.ok_or(DeviceError::UnsupportedResource)
}

fn checked(root: &Root, item: &Evidence) -> Result<Checked, DeviceError> {
    let name = leaf(item)?;
    let parent =
        super::discovery::eligible_parent(root, &item.parents, &item.proofs, name.as_ref())?;
    let resource = parent
        .as_ref()
        .unwrap_or(root)
        .mutation_resource(&name)?
        .ok_or(DeviceError::UnknownFile)?;
    let (object, stamp) = catalog_keys(resource.identity);
    if object != item.object || stamp != item.stamp {
        return Err(DeviceError::ResourceChanged);
    }
    Ok(Checked { parent, resource })
}

fn matching(grant: &Grant, item: &Evidence) -> bool {
    if let Some(files) = &grant.picked_files {
        return item.parents.is_empty()
            && leaf(item).is_ok_and(|name| {
                files.iter().any(|file| {
                    file.name == name.as_str() && catalog_keys(file.identity).0 == item.object
                })
            })
            && grant
                .root
                .persistent_key()
                .is_ok_and(|key| key == item.root_key);
    }
    grant
        .root
        .persistent_key()
        .is_ok_and(|key| key == item.root_key)
}

impl DeviceState {
    pub(crate) fn picked_search_objects(&self, workspace: uuid::Uuid) -> Option<Vec<String>> {
        let workspace = workspace.to_string();
        let state = self.0.lock().unwrap();
        let grant = state
            .active
            .as_ref()
            .filter(|grant| grant.workspace.as_deref() == Some(&workspace))?;
        Some(
            grant
                .picked_files
                .as_ref()?
                .iter()
                .map(|file| {
                    catalog_keys(file.identity)
                        .0
                        .iter()
                        .map(|byte| format!("{byte:02X}"))
                        .collect()
                })
                .collect(),
        )
    }

    pub(crate) fn search_access(&self, item: &Evidence) -> Access {
        let Ok(_read) = self.mutation_read_lease() else {
            return Access::Changed;
        };
        let root = self
            .0
            .lock()
            .unwrap()
            .active
            .as_ref()
            .filter(|grant| matching(grant, item))
            .map(|grant| (grant.root.clone(), grant.scope_cancelled.clone()));
        match root {
            None => Access::Indexed,
            Some((root, cancel))
                if checked(&root, item).is_ok()
                    && !cancel.load(std::sync::atomic::Ordering::Acquire) =>
            {
                Access::Verified
            }
            Some(_) => Access::Changed,
        }
    }

    pub(crate) fn search_action(
        &self,
        item: &Evidence,
        action: Action,
    ) -> Result<Vec<u8>, DeviceError> {
        self.search_action_with(item, action, handoff)
    }

    fn search_action_with(
        &self,
        item: &Evidence,
        action: Action,
        open: impl FnOnce(&Path, Action) -> Result<(), DeviceError>,
    ) -> Result<Vec<u8>, DeviceError> {
        let _lease = self.mutation_read_lease()?;
        let (root, cancel, path) = self
            .0
            .lock()
            .unwrap()
            .active
            .as_ref()
            .filter(|grant| matching(grant, item))
            .map(|grant| {
                (
                    grant.root.clone(),
                    grant.scope_cancelled.clone(),
                    grant.selected_path.clone(),
                )
            })
            .ok_or(DeviceError::ScopeInactive)?;
        enact(item, action, &root, &cancel, &path, |target, action| {
            let session = self.0.lock().unwrap();
            if !session
                .active
                .as_ref()
                .is_some_and(|grant| std::sync::Arc::ptr_eq(&grant.root, &root))
            {
                return Err(DeviceError::ScopeInactive);
            }
            open(target, action)
        })
    }

    pub(crate) fn registered_access(&self, item: &Evidence, path: &Path) -> Access {
        let Ok(_lease) = self.mutation_read_lease() else {
            return Access::Changed;
        };
        if super::discovery::dot_path(path) {
            return Access::Changed;
        }
        match Root::open(path) {
            Ok(root)
                if root.persistent_key().is_ok_and(|key| key == item.root_key)
                    && checked(&root, item).is_ok() =>
            {
                Access::Verified
            }
            _ => Access::Changed,
        }
    }

    pub(crate) fn registered_action(
        &self,
        item: &Evidence,
        path: &Path,
        action: Action,
    ) -> Result<Vec<u8>, DeviceError> {
        let _lease = self.mutation_read_lease()?;
        if super::discovery::dot_path(path) {
            return Err(DeviceError::ExcludedResource);
        }
        let root = Root::open(path)?;
        if root.persistent_key()? != item.root_key {
            return Err(DeviceError::ResourceChanged);
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        enact(item, action, &root, &cancel, path, handoff)
    }
}

fn enact(
    item: &Evidence,
    action: Action,
    root: &Root,
    cancel: &std::sync::atomic::AtomicBool,
    path: &Path,
    open: impl FnOnce(&Path, Action) -> Result<(), DeviceError>,
) -> Result<Vec<u8>, DeviceError> {
    let verified = checked(root, item)?;
    let parent = verified.parent.as_ref().unwrap_or(root);
    let start = Instant::now();
    let name = leaf(item)?;
    let extension = Path::new(&name)
        .extension()
        .and_then(|suffix| suffix.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(action, Action::Open)
        && !matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "txt" | "md" | "markdown" | "json" | "csv" | "pdf"
        )
    {
        return Err(DeviceError::UnsupportedResource);
    }
    if matches!(action, Action::Preview) {
        if !matches!(extension.as_str(), "png" | "jpg" | "jpeg") {
            return Err(DeviceError::UnsupportedResource);
        }
        use sha2::{Digest, Sha256};
        let bytes = read::read(
            parent,
            &verified.resource,
            super::MAX_READ_BYTES,
            cancel,
            start,
        )?;
        if Sha256::digest(&bytes).as_slice() != item.digest {
            return Err(DeviceError::ResourceChanged);
        }
        let thumbnail = super::preview::thumbnail(&bytes, cancel, start)?;
        return if cancel.load(std::sync::atomic::Ordering::Acquire) {
            Err(DeviceError::Cancelled)
        } else {
            Ok(thumbnail)
        };
    }
    if read::analysis_content_digest(parent, &verified.resource, cancel, start)? != item.digest {
        return Err(DeviceError::ResourceChanged);
    }
    // The desktop shell needs a filesystem path. Rewalk the picker path and
    // compare the pinned root, parent chain, object and stamp before handoff.
    let by_path = Root::open(path)?;
    if by_path.persistent_key()? != item.root_key {
        return Err(DeviceError::ResourceChanged);
    }
    checked(&by_path, item)?;
    let target = item
        .parents
        .iter()
        .fold(path.to_path_buf(), |path, part| path.join(part))
        .join(name);
    open(&target, action)?;
    Ok(Vec::new())
}

#[cfg(target_os = "macos")]
fn handoff(path: &Path, action: Action) -> Result<(), DeviceError> {
    let mut open = std::process::Command::new("/usr/bin/open");
    if matches!(action, Action::Reveal) {
        open.arg("-R");
    }
    open.arg("--")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = open.spawn().map_err(|_| DeviceError::Unavailable)?;
    // Reap the process away from the scope lock.
    tauri::async_runtime::spawn_blocking(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn handoff(path: &Path, action: Action) -> Result<(), DeviceError> {
    use std::{
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        },
        UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW},
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // CoInitializeEx succeeded on this same worker thread.
            unsafe { CoUninitialize() }
        }
    }
    let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
    if unsafe { CoInitializeEx(null(), mode) } < 0 {
        return Err(DeviceError::Unavailable);
    }
    let _apartment = Apartment;
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    if matches!(action, Action::Reveal) {
        // A fully qualified PIDL with zero children selects that item in its parent.
        let id = unsafe { ILCreateFromPathW(wide.as_ptr()) };
        if id.is_null() {
            return Err(DeviceError::Unavailable);
        }
        let status = unsafe { SHOpenFolderAndSelectItems(id, 0, null(), 0) };
        unsafe { ILFree(id) };
        return if status >= 0 {
            Ok(())
        } else {
            Err(DeviceError::Unavailable)
        };
    }
    let verb = [111_u16, 112, 101, 110, 0];
    let code =
        unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), wide.as_ptr(), null(), null(), 1) };
    if code as isize > 32 {
        Ok(())
    } else {
        Err(DeviceError::Unavailable)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn handoff(_: &Path, _: Action) -> Result<(), DeviceError> {
    Err(DeviceError::UnsupportedResource)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{
        device::Selection,
        persistence::{
            Store,
            search::tests::{seed, semantic},
            tests::Directory,
        },
    };
    use serde_json::Value;
    use uuid::Uuid;

    #[test]
    fn search_file_picker_discovers_only_confirmed_files() {
        let fixture = Directory::new();
        std::fs::create_dir_all(&fixture.0).unwrap();
        let root = fixture.0.canonicalize().unwrap();
        let chosen = root.join("chosen.txt");
        std::fs::write(&chosen, b"selected").unwrap();
        std::fs::write(root.join("sibling.txt"), b"outside the grant").unwrap();
        let device = DeviceState::default();
        device.page_ready();
        let selection = device
            .finish_files_picker(device.begin_picker().unwrap(), Some(vec![chosen]))
            .unwrap();
        let Selection::Selected { scope } = selection else {
            panic!("file picker did not grant scope");
        };
        let work = device
            .start(&scope.scope_id.to_string(), 1, None)
            .unwrap()
            .unwrap();
        let store = Store::start(&root.join("db")).unwrap();
        let listing = device
            .discover_and_reconcile(work, Some(&Ok(store)))
            .unwrap();
        assert!(listing.workspace_id.is_some());
        let ids = device
            .listing_files(scope.scope_id, listing.generation.unwrap())
            .unwrap();
        assert_eq!(ids.len(), 1);
        let wire = serde_json::to_value(&listing).unwrap();
        assert_eq!(wire["files"][0]["displayName"], "chosen.txt");
        assert!(
            device
                .mutation_lease(scope.scope_id, listing.generation.unwrap())
                .is_err()
        );
    }

    #[test]
    fn search_checks_root_and_live_file_before_open_reveal_or_preview() {
        tauri::async_runtime::block_on(async {
            let fixture = Directory::new();
            let root = fixture.0.join("scope");
            let other = fixture.0.join("wrong");
            std::fs::create_dir_all(root.join("Notes")).unwrap();
            std::fs::create_dir(&other).unwrap();
            let root = root.canonicalize().unwrap();
            let other = other.canonicalize().unwrap();
            let original = root.join("Notes/scene.jpg");
            std::fs::write(
                &original,
                include_bytes!("../../../fixtures/ingestion-experiment/apple.jpg"),
            )
            .unwrap();
            let store = Store::start(&fixture.0.join("db")).unwrap();
            let device = DeviceState::default();
            device.page_ready();
            let selected = device
                .finish_picker(device.begin_picker().unwrap(), Some(root.clone()))
                .unwrap();
            let selected: Value = serde_json::to_value(selected).unwrap();
            let scope = Uuid::parse_str(selected["scope"]["scopeId"].as_str().unwrap()).unwrap();
            let work = device.start(&scope.to_string(), 1, None).unwrap().unwrap();
            let discovery = tauri::async_runtime::spawn_blocking({
                let device = device.clone();
                let store = store.clone();
                move || {
                    device
                        .discover_and_reconcile(work, Some(&Ok(store)))
                        .unwrap()
                }
            })
            .await
            .unwrap();
            let listing = serde_json::to_value(discovery).unwrap();
            let file_id = Uuid::parse_str(listing["files"][0]["fileId"].as_str().unwrap()).unwrap();
            let source = device
                .catalog_resource(&scope.to_string(), file_id)
                .unwrap();
            let workspace = source.workspace.clone();
            let digest = source.digest().unwrap();
            let version = store
                .current_version(workspace.clone(), source.object, source.stamp)
                .await
                .unwrap()
                .unwrap();
            store
                .write(move |db| {
                    seed(
                        db,
                        &workspace,
                        &[(
                            version,
                            digest,
                            semantic("Red apple on green paper", "fruit"),
                        )],
                    )
                })
                .await
                .unwrap();
            let items = store.search_candidates(None, "red apple").await.unwrap();
            let hit = &items[0];
            let fake = |path: &Path, _| {
                assert_eq!(path, &original);
                Ok(())
            };
            assert_eq!(device.search_access(hit), Access::Verified);
            assert!(device.search_action_with(hit, Action::Open, fake).is_ok());
            assert!(device.search_action_with(hit, Action::Reveal, fake).is_ok());
            assert!(
                device
                    .search_action_with(hit, Action::Preview, |_, _| panic!(
                        "preview launched opener"
                    ))
                    .unwrap()
                    .starts_with(b"\x89PNG")
            );
            device.clear(&scope.to_string()).unwrap();
            assert_eq!(device.search_access(hit), Access::Indexed);
            assert_eq!(
                device.search_action_with(hit, Action::Open, |_, _| panic!("revoked opener")),
                Err(DeviceError::ScopeInactive)
            );
            assert!(matches!(
                device.finish_matching_picker(
                    device.begin_picker().unwrap(),
                    Some(other),
                    Some(&hit.root_key)
                ),
                Err(DeviceError::ScopeInactive)
            ));
            assert!(matches!(
                device.finish_matching_picker(
                    device.begin_picker().unwrap(),
                    Some(root.clone()),
                    Some(&hit.root_key)
                ),
                Ok(Selection::Selected { .. })
            ));
            assert_eq!(device.search_access(hit), Access::Verified);
            let relocated = root.join("relocated.jpg");
            std::fs::rename(&original, &relocated).unwrap();
            assert_eq!(device.search_access(hit), Access::Changed);
            assert!(
                device
                    .search_action_with(hit, Action::Reveal, |_, _| panic!("relocated opener"))
                    .is_err()
            );
            std::fs::rename(&relocated, &original).unwrap();
            std::fs::write(&original, b"modified").unwrap();
            assert_eq!(device.search_access(hit), Access::Changed);
            assert!(
                device
                    .search_action_with(hit, Action::Open, |_, _| panic!("modified opener"))
                    .is_err()
            );
            std::fs::remove_file(&original).unwrap();
            assert_eq!(device.search_access(hit), Access::Changed);
        });
    }
}
