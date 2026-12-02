use super::{DeviceError, DeviceState, Root, catalog_keys};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use uuid::Uuid;

pub(crate) struct Lease {
    state: DeviceState,
    scope: Uuid,
    generation: Uuid,
    id: Uuid,
    root: Arc<Root>,
    pub workspace: String,
}

pub(crate) struct Observation {
    pub object: Vec<u8>,
    pub stamp: Vec<u8>,
    pub digest: [u8; 32],
    pub size: Option<u64>,
}

impl DeviceState {
    pub(crate) fn mutation_lease(
        &self,
        scope: Uuid,
        generation: Uuid,
    ) -> Result<Lease, DeviceError> {
        let mut state = self.0.lock().unwrap();
        if state.operation.is_some()
            || state.mutation.is_some()
            || state.picker.is_some()
            || state.mutation_readers != 0
        {
            return Err(DeviceError::Busy);
        }
        let grant = state
            .active
            .as_ref()
            .filter(|g| {
                g.scope.scope_id == scope
                    && g.picked_files.is_none()
                    && g.listing
                        .as_ref()
                        .is_some_and(|(id, _, _)| *id == generation)
            })
            .ok_or(DeviceError::ScopeInactive)?;
        let id = Uuid::new_v4();
        let lease = Lease {
            state: self.clone(),
            scope,
            generation,
            id,
            root: grant.root.clone(),
            workspace: grant.workspace.clone().ok_or(DeviceError::Unavailable)?,
        };
        state.mutation = Some(id);
        Ok(lease)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.state.0.lock().unwrap();
        if state.mutation == Some(self.id) {
            state.mutation = None;
        }
    }
}

impl Lease {
    pub(crate) fn catalog_sources(&self) -> Result<Vec<super::CatalogResource>, DeviceError> {
        let state = self.state.0.lock().unwrap();
        let grant = state
            .active
            .as_ref()
            .filter(|grant| {
                state.mutation == Some(self.id)
                    && grant.scope.scope_id == self.scope
                    && grant
                        .listing
                        .as_ref()
                        .is_some_and(|(id, _, _)| *id == self.generation)
            })
            .ok_or(DeviceError::ScopeInactive)?;
        Ok(grant
            .resources
            .values()
            .map(|resource| {
                let (object, stamp) = catalog_keys(resource.identity);
                super::CatalogResource {
                    workspace: self.workspace.clone(),
                    object,
                    stamp,
                    root: self.root.clone(),
                    resource: resource.clone(),
                    cancelled: grant.catalog_cancelled.clone(),
                }
            })
            .collect())
    }

    pub(crate) fn live(&self) -> bool {
        let state = self.state.0.lock().unwrap();
        state.mutation == Some(self.id)
            && state
                .active
                .as_ref()
                .is_some_and(|g| g.scope.scope_id == self.scope)
    }

    pub(crate) fn listed(&self) -> std::collections::HashMap<String, (Vec<u8>, Vec<u8>)> {
        self.state
            .0
            .lock()
            .unwrap()
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == self.scope)
            .into_iter()
            .flat_map(|grant| grant.resources.values())
            .filter_map(|entry| {
                Some((
                    {
                        let mut parts = entry.parents.clone();
                        parts.push(entry.name.to_str()?.to_owned());
                        parts.join("/")
                    },
                    catalog_keys(entry.identity),
                ))
            })
            .collect()
    }

    pub(crate) fn invalidate_listing(&self) -> Result<(), DeviceError> {
        let mut state = self.state.0.lock().unwrap();
        let grant = state
            .active
            .as_mut()
            .filter(|g| {
                g.scope.scope_id == self.scope
                    && g.listing
                        .as_ref()
                        .is_some_and(|(id, _, _)| *id == self.generation)
            })
            .ok_or(DeviceError::ScopeInactive)?;
        grant.catalog_cancelled.store(true, Ordering::Release);
        grant.resources = Arc::default();
        grant.listing = None;
        grant.discovery_scan = None;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn observe(
        &self,
        path: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<Observation>, DeviceError> {
        observe(&self.root, path, &Vec::new(), cancel)
    }

    pub(crate) fn observe_bound(
        &self,
        path: &str,
        proofs: &Parents,
        cancel: &AtomicBool,
    ) -> Result<Option<Observation>, DeviceError> {
        observe(&self.root, path, proofs, cancel)
    }

    pub(crate) fn absent_bound(&self, path: &str, proofs: &Parents) -> Result<bool, DeviceError> {
        absent(&self.root, path, proofs)
    }

    pub(crate) fn reconcile(
        &self,
        store: &crate::persistence::Store,
    ) -> Result<(), crate::persistence::Error> {
        recover(&self.root, store, &AtomicBool::new(false), || self.live())
    }

    pub(crate) fn root_identity(&self) -> Result<Vec<u8>, DeviceError> {
        self.root.persistent_key()
    }

    pub(crate) fn supported(&self) -> Result<(), DeviceError> {
        self.root.mutation_supported()
    }

    pub(crate) fn rename_bound<F: FnOnce() -> bool>(
        &self,
        from: &str,
        to: &str,
        object: &[u8],
        stamp: &[u8],
        digest: &[u8; 32],
        cancel: &AtomicBool,
        from_proofs: &Parents,
        to_proofs: &Parents,
        claim: F,
    ) -> Result<(), DeviceError> {
        let from_parts = existing_components(from)?;
        let to_parts = existing_components(to)?;
        let (from_name, from_dirs) = from_parts.split_last().ok_or(DeviceError::InvalidRequest)?;
        let (to_name, to_dirs) = to_parts.split_last().ok_or(DeviceError::InvalidRequest)?;
        if from_dirs == to_dirs
            && crate::organization::model::name_key(from_name)
                == crate::organization::model::name_key(to_name)
        {
            return Err(DeviceError::InvalidRequest);
        }
        let source = walk(&self.root, from_dirs, Some(from_proofs))?;
        let same_parent = from_proofs == to_proofs;
        if same_parent && from_dirs != to_dirs {
            return Err(DeviceError::InvalidRequest);
        }
        let destination = if same_parent {
            None
        } else {
            Some(walk(&self.root, to_dirs, Some(to_proofs))?)
        };

        let resource = source
            .parent()
            .mutation_resource(from_name)?
            .ok_or(DeviceError::UnknownFile)?;
        let (observed_object, observed_stamp) = catalog_keys(resource.identity);
        if observed_object != object || observed_stamp != stamp {
            return Err(DeviceError::ResourceChanged);
        }
        source.parent().mutation_rename(
            &resource,
            &self.root,
            from,
            destination.as_ref().map(Chain::parent),
            to,
            digest,
            cancel,
            || {
                if walk(&self.root, from_dirs, Some(from_proofs)).is_err()
                    || walk(&self.root, to_dirs, Some(to_proofs)).is_err()
                {
                    return false;
                }
                let state = self.state.0.lock().unwrap();
                state.mutation == Some(self.id)
                    && state
                        .active
                        .as_ref()
                        .is_some_and(|g| g.scope.scope_id == self.scope)
                    && claim()
            },
        )
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
impl Root {
    pub(super) fn mutation_resource(
        &self,
        _: &str,
    ) -> Result<Option<super::Resource>, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }

    fn mutation_absent(&self, _: &str) -> Result<bool, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }

    fn mutation_supported(&self) -> Result<(), DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }

    fn mutation_rename(
        &self,
        _: &super::Resource,
        _: &Root,
        _: &str,
        _: Option<&Root>,
        _: &str,
        _: &[u8; 32],
        _: &AtomicBool,
        _: impl FnOnce() -> bool,
    ) -> Result<(), DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
}

pub(crate) struct ReadLease(DeviceState);
impl Drop for ReadLease {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().mutation_readers -= 1;
    }
}

impl DeviceState {
    pub(crate) fn mutation_read_lease(&self) -> Result<ReadLease, DeviceError> {
        let mut state = self.0.lock().unwrap();
        if state.mutation.is_some() {
            return Err(DeviceError::Busy);
        }
        state.mutation_readers += 1;
        Ok(ReadLease(self.clone()))
    }
}

fn observe(
    root: &Root,
    path: &str,
    proofs: &Parents,
    cancel: &AtomicBool,
) -> Result<Option<Observation>, DeviceError> {
    let parts = existing_components(path)?;
    let (leaf, parents) = parts.split_last().ok_or(DeviceError::InvalidRequest)?;
    let chain = walk(root, parents, Some(proofs))?;
    let Some(resource) = chain.parent().mutation_resource(leaf)? else {
        return Ok(None);
    };
    let digest = super::read::content_digest(chain.parent(), &resource, cancel, Instant::now())?;
    walk(root, parents, Some(proofs))?;
    let (object, stamp) = catalog_keys(resource.identity);
    Ok(Some(Observation {
        object,
        stamp,
        digest,
        size: resource.size,
    }))
}

fn absent(root: &Root, path: &str, proofs: &Parents) -> Result<bool, DeviceError> {
    let parts = existing_components(path)?;
    let (leaf, parents) = parts.split_last().ok_or(DeviceError::InvalidRequest)?;
    walk(root, parents, Some(proofs))?
        .parent()
        .mutation_absent(leaf)
}

pub(super) fn recover(
    root: &Root,
    store: &crate::persistence::Store,
    cancel: &AtomicBool,
    live: impl Fn() -> bool,
) -> Result<(), crate::persistence::Error> {
    use crate::persistence::{Error, execution::Outcome};
    let root_key = root.persistent_key().map_err(|_| Error::Unavailable)?;
    tauri::async_runtime::block_on(async {
        for (id, path, parents) in store.pending_directories(root_key.clone()).await? {
            if cancel.load(Ordering::Acquire) || !live() {
                return Err(Error::Busy);
            }
            let (state, reason) = if matches!(absent(root, &path, &parents), Ok(true)) {
                ("skipped", "notApplied")
            } else {
                ("needsReview", "needsReview")
            };
            store
                .record_directory(id, state, None, Some(reason), true)
                .await?;
        }
        for (id, item) in store.pending_moves(root_key).await? {
            if cancel.load(Ordering::Acquire) || !live() {
                return Err(Error::Busy);
            }
            let from = absent(root, &item.from, &item.from_parents);
            let to = absent(root, &item.to, &item.to_parents);
            let outcome = match (from, to) {
                (Ok(true), Ok(false)) => match observe(root, &item.to, &item.to_parents, cancel) {
                    Ok(Some(proof))
                        if proof.object == item.object
                            && proof.digest == item.digest
                            && stable_stamp(&proof.stamp, &item.stamp)
                            && matches!(absent(root, &item.from, &item.from_parents), Ok(true)) =>
                    {
                        Outcome::Done(proof)
                    }
                    _ => Outcome::Review("needsReview"),
                },
                (Ok(false), Ok(true)) => {
                    match observe(root, &item.from, &item.from_parents, cancel) {
                        Ok(Some(proof))
                            if proof.object == item.object
                                && proof.digest == item.digest
                                && proof.stamp == item.stamp
                                && matches!(absent(root, &item.to, &item.to_parents), Ok(true)) =>
                        {
                            Outcome::Skipped("notApplied")
                        }
                        _ => Outcome::Review("needsReview"),
                    }
                }
                _ => Outcome::Review("needsReview"),
            };
            if cancel.load(Ordering::Acquire) || !live() {
                return Err(Error::Busy);
            }
            store.record_move(id, item, outcome, true).await?;
        }
        Ok(())
    })
}

pub(crate) fn stable_stamp(a: &[u8], b: &[u8]) -> bool {
    let from = if cfg!(windows) { 9 } else { 17 };
    a.get(from..)
        .zip(b.get(from..))
        .is_some_and(|(a, b)| !a.is_empty() && a == b)
}

pub(crate) type Parents = Vec<Vec<u8>>;

pub(crate) fn components(path: &str) -> Result<Vec<&str>, DeviceError> {
    path_components(path, false)
}

pub(crate) fn existing_components(path: &str) -> Result<Vec<&str>, DeviceError> {
    path_components(path, true)
}

fn path_components(path: &str, existing: bool) -> Result<Vec<&str>, DeviceError> {
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() > 17
        || path.len() > 240
        || path.encode_utf16().count() > 240
        || parts
            .last()
            .is_none_or(|name| !crate::organization::model::valid_component(name))
        || parts[..parts.len() - 1].iter().any(|part| {
            if existing {
                !crate::organization::model::valid_component(part)
            } else {
                !crate::organization::model::destination_folder_name(part)
            }
        })
    {
        return Err(DeviceError::InvalidRequest);
    }
    Ok(parts)
}

struct Chain<'a> {
    root: &'a Root,
    pins: Vec<Root>,
    proofs: Parents,
}

impl Chain<'_> {
    fn parent(&self) -> &Root {
        self.pins.last().unwrap_or(self.root)
    }
}

fn walk<'a>(
    root: &'a Root,
    parts: &[&str],
    expected: Option<&Parents>,
) -> Result<Chain<'a>, DeviceError> {
    if expected.is_some_and(|proofs| proofs.len() != parts.len()) {
        return Err(DeviceError::ResourceChanged);
    }
    let mut chain = Chain {
        root,
        pins: Vec::with_capacity(parts.len()),
        proofs: Vec::with_capacity(parts.len()),
    };
    for (index, name) in parts.iter().enumerate() {
        let child = if expected.is_some() {
            if !crate::organization::model::valid_component(name) {
                return Err(DeviceError::InvalidRequest);
            }
            chain.parent().discovery_child(name)?
        } else {
            if !crate::organization::model::destination_folder_name(name) {
                return Err(DeviceError::InvalidRequest);
            }
            chain.parent().mutation_child(name)?
        };
        let identity = child.persistent_key()?;
        if expected.is_some_and(|proofs| proofs[index] != identity) {
            return Err(DeviceError::ResourceChanged);
        }
        chain.pins.push(child);
        chain.proofs.push(identity);
    }
    Ok(chain)
}

pub(super) fn tracked_parent(
    root: &Root,
    path: &[String],
    proofs: &Parents,
) -> Result<Box<Root>, DeviceError> {
    super::discovery::discovery_parent(root, path, proofs).map(Box::new)
}

impl Lease {
    pub(crate) fn parents(&self, names: &[&str]) -> Result<Parents, DeviceError> {
        Ok(walk(&self.root, names, None)?.proofs)
    }

    pub(crate) fn directory(&self, names: &[&str]) -> Result<super::Destination, DeviceError> {
        self.root.probe_destination(names)
    }

    pub(crate) fn mkdir(
        &self,
        path: &str,
        expected: &Parents,
        claim: impl FnOnce() -> bool,
    ) -> Result<Vec<u8>, DeviceError> {
        let parts = components(path)?;
        let (name, parents) = parts.split_last().ok_or(DeviceError::InvalidRequest)?;
        if !crate::organization::model::destination_folder_name(name) {
            return Err(DeviceError::InvalidRequest);
        }
        let parent = walk(&self.root, parents, Some(expected))?;
        if !parent.parent().mutation_absent(name)? {
            return Err(DeviceError::TargetOccupied);
        }
        walk(&self.root, parents, Some(expected))?;
        {
            let state = self.state.0.lock().unwrap();
            if state.mutation != Some(self.id)
                || !state
                    .active
                    .as_ref()
                    .is_some_and(|grant| grant.scope.scope_id == self.scope)
                || !claim()
            {
                return Err(DeviceError::Cancelled);
            }
        }
        let created = parent.parent().mutation_mkdir(name)?;
        let identity = created.persistent_key()?;
        let rebound = walk(&self.root, parents, Some(expected))?;
        if rebound.parent().mutation_child(name)?.persistent_key()? != identity {
            return Err(DeviceError::ResourceChanged);
        }
        Ok(identity)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
impl Root {
    fn mutation_child(&self, _: &str) -> Result<Self, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn mutation_mkdir(&self, _: &str) -> Result<Self, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
    fn probe_destination(&self, _: &[&str]) -> Result<super::Destination, DeviceError> {
        Err(DeviceError::UnsupportedResource)
    }
}

impl super::CatalogResource {
    pub(crate) fn folder_proofs(&self, parts: &[&str]) -> Result<Parents, DeviceError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(DeviceError::ScopeInactive);
        }
        Ok(walk(&self.root, parts, None)?.proofs)
    }
}
