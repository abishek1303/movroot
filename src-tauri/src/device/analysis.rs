use super::{
    DeviceError, DeviceState,
    preparation::{self, Prepared},
    read,
};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};
use uuid::Uuid;

pub use super::preparation::{
    Content, Coverage as AnalysisCoverage, ImageMode, ORIGINAL_IMAGE_LIMIT, PDF_LIMIT,
    Prepared as PreparedFile,
};

fn safe_display_char(ch: char) -> char {
    if ch.is_control()
        || matches!(ch, '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202f}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    {
        '�'
    } else {
        ch
    }
}

impl DeviceState {
    pub(crate) fn scoped_selection(
        &self,
        scope: Uuid,
        generation: Uuid,
        ids: &[Uuid],
    ) -> Result<(String, Vec<super::CatalogResource>), DeviceError> {
        let state = self.0.lock().unwrap();
        if state.mutation.is_some()
            || state
                .operation
                .as_ref()
                .is_some_and(|operation| operation.discovering)
        {
            return Err(DeviceError::Busy);
        }
        let grant = state
            .active
            .as_ref()
            .filter(|grant| {
                grant.scope.scope_id == scope
                    && grant
                        .listing
                        .as_ref()
                        .is_some_and(|(id, _, _)| *id == generation)
            })
            .ok_or(DeviceError::ScopeInactive)?;
        let workspace = grant.workspace.clone().ok_or(DeviceError::Unavailable)?;
        let mut unique = std::collections::HashSet::with_capacity(ids.len());
        let files = ids
            .iter()
            .map(|id| {
                if !unique.insert(*id) {
                    return Err(DeviceError::InvalidRequest);
                }
                let resource = grant.resources.get(id).ok_or(DeviceError::UnknownFile)?;
                let (object, stamp) = super::catalog_keys(resource.identity);
                Ok(super::CatalogResource {
                    workspace: workspace.clone(),
                    object,
                    stamp,
                    root: grant.root.clone(),
                    resource: resource.clone(),
                    cancelled: grant.catalog_cancelled.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((grant.scope.label.clone(), files))
    }

    pub(crate) fn listing_files(
        &self,
        scope: Uuid,
        generation: Uuid,
    ) -> Result<Vec<Uuid>, DeviceError> {
        let state = self.0.lock().unwrap();
        if state.mutation.is_some()
            || state
                .operation
                .as_ref()
                .is_some_and(|operation| operation.discovering)
        {
            return Err(DeviceError::Busy);
        }
        let grant = state
            .active
            .as_ref()
            .filter(|grant| grant.scope.scope_id == scope)
            .ok_or(DeviceError::ScopeInactive)?;
        let (_, files, _) = grant
            .listing
            .as_ref()
            .filter(|(id, _, _)| *id == generation)
            .ok_or(DeviceError::ScopeInactive)?;
        Ok(files.iter().map(|file| file.file_id).collect())
    }

    pub(crate) fn with_listing<T>(
        &self,
        scope: Uuid,
        generation: Uuid,
        action: impl FnOnce() -> T,
    ) -> Result<T, DeviceError> {
        let state = self.0.lock().unwrap();
        if state.mutation.is_some()
            || state
                .operation
                .as_ref()
                .is_some_and(|operation| operation.discovering)
        {
            return Err(DeviceError::Busy);
        }
        let grant = state.active.as_ref().ok_or(DeviceError::ScopeInactive)?;
        if grant.scope.scope_id != scope
            || grant
                .listing
                .as_ref()
                .is_none_or(|(id, _, _)| *id != generation)
        {
            return Err(DeviceError::ScopeInactive);
        }
        Ok(action())
    }
}

impl super::CatalogResource {
    pub(crate) fn file_id(&self) -> Uuid {
        self.resource.id
    }
    pub(crate) fn name(&self) -> String {
        self.resource
            .name
            .to_string_lossy()
            .chars()
            .map(safe_display_char)
            .take(255)
            .collect()
    }
    pub(crate) fn extension(&self) -> String {
        Path::new(&self.resource.name)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_owned()
    }
    pub(crate) fn prepare_for_run(
        &self,
        mode: ImageMode,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<(Prepared, [u8; 32]), DeviceError> {
        let started = Instant::now();
        let bytes = read::read(
            &self.root,
            &self.resource,
            read::MAX_BYTES,
            cancelled,
            started,
        )?;
        let digest = Sha256::digest(&bytes).into();
        let prepared = preparation::prepare(
            bytes,
            &self.extension().to_ascii_lowercase(),
            mode,
            cancelled,
            started,
        )?;
        Ok((prepared, digest))
    }
}
