use super::{DeviceError, DeviceState, preparation, read};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::Instant,
};
use uuid::Uuid;

pub use super::preparation::{
    AnalysisInput, Content, Coverage as AnalysisCoverage, ImageMode, ORIGINAL_IMAGE_LIMIT,
    PDF_LIMIT, Prepared as PreparedFile,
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
        let resources = grant.resources.clone();
        let label = grant.scope.label.clone();
        let root = grant.root.clone();
        let cancelled = grant.catalog_cancelled.clone();
        drop(state);
        let mut unique = std::collections::HashSet::with_capacity(ids.len());
        let files = ids
            .iter()
            .map(|id| {
                if !unique.insert(*id) {
                    return Err(DeviceError::InvalidRequest);
                }
                if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(DeviceError::ScopeInactive);
                }
                let resource = resources.get(id).ok_or(DeviceError::UnknownFile)?;
                let (object, stamp) = super::catalog_keys(resource.identity);
                Ok(super::CatalogResource {
                    workspace: workspace.clone(),
                    object,
                    stamp,
                    root: root.clone(),
                    resource: resource.clone(),
                    cancelled: cancelled.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((label, files))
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
    pub(crate) fn preparation_weight(&self) -> u32 {
        let mib = 1024 * 1024;
        self.resource
            .size
            .unwrap_or(16 * mib)
            .min(16 * mib)
            .div_ceil(mib) as u32
            + 4
    }

    pub(crate) fn prepare_for_run(
        &self,
        mode: ImageMode,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<AnalysisInput, DeviceError> {
        use preparation::{Metadata, SampleKind};
        let started = Instant::now();
        read::check_analysis(cancelled, started)?;
        super::discovery::check_file(&self.root, &self.resource)?;
        let (mut file, length) = self.root.open_file(&self.resource)?;
        let suffix = self.extension().to_ascii_lowercase();
        let mut prefix = vec![0; length.min(32 * 1024) as usize];
        file.read_exact(&mut prefix)
            .map_err(|_| DeviceError::Unavailable)?;
        let local = |kind| Metadata {
            kind,
            source_bytes: length,
            entries: None,
            examined_entries: None,
            archive_types: None,
            channels: None,
            sample_rate_hz: None,
        };
        let mut metadata = local(match suffix.as_str() {
            "csv" | "tsv" | "json" | "jsonl" | "xml" => "data",
            "txt" | "md" | "log" | "rs" | "py" | "js" | "ts" | "sh" => "text",
            _ => "binary",
        });
        let mut prepared = None;
        let archive = prefix.starts_with(b"PK\x03\x04") || prefix.starts_with(b"PK\x05\x06");
        let image = matches!(
            image::guess_format(&prefix),
            Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg)
        );
        let size = usize::try_from(length).unwrap_or(usize::MAX);
        if archive {
            metadata = local("archive");
            if let Ok(directory) = super::archive::Directory::read(&mut file, length) {
                let (total, seen, types) = directory.summary();
                metadata.archive_types = Some(types);
                metadata.entries = Some(total);
                metadata.examined_entries = Some(seen);
                if length <= read::ANALYSIS_DIGEST_LIMIT as u64 {
                    if let Some(text) =
                        directory.office_excerpt(&mut file, &suffix, cancelled, started)?
                    {
                        prepared = Some(preparation::sample(text, size, SampleKind::OfficeText));
                    }
                }
            }
        } else if image || prefix.starts_with(b"%PDF-") {
            metadata = local(if image { "image" } else { "pdf" });
            let limit = if image {
                16 * 1024 * 1024
            } else {
                4 * 1024 * 1024
            };
            if size <= limit {
                file.seek(SeekFrom::Start(0))
                    .map_err(|_| DeviceError::Unavailable)?;
                let mut bytes = vec![0; size];
                for chunk in bytes.chunks_mut(32 * 1024) {
                    read::check_analysis(cancelled, started)?;
                    file.read_exact(chunk)
                        .map_err(|_| DeviceError::Unavailable)?;
                }
                let result = if !image && size > PDF_LIMIT {
                    preparation::pdf_excerpt(&bytes, cancelled, started).map(|sample| {
                        sample.map(|text| preparation::sample(text, size, SampleKind::PdfText))
                    })
                } else {
                    preparation::prepare(bytes, &suffix, mode, cancelled, started).map(Some)
                };
                match result {
                    Ok(value) => prepared = value,
                    Err(DeviceError::LimitExceeded | DeviceError::UnsupportedResource) => {}
                    Err(error) => return Err(error),
                }
            }
        } else if prefix.starts_with(b"\x7fELF") || prefix.starts_with(b"MZ") {
            metadata = local("executable");
        } else if matches!(
            suffix.as_str(),
            "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus"
        ) {
            metadata = local("audio");
            if prefix.len() >= 36 && prefix.starts_with(b"RIFF") && &prefix[8..16] == b"WAVEfmt " {
                metadata.channels = Some(u16::from_le_bytes(prefix[22..24].try_into().unwrap()));
                metadata.sample_rate_hz =
                    Some(u32::from_le_bytes(prefix[24..28].try_into().unwrap()));
            }
        } else if matches!(
            suffix.as_str(),
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "mpeg"
        ) {
            metadata = local("video");
        } else if matches!(
            suffix.as_str(),
            "zip" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "pdf"
        ) {
            return Err(DeviceError::DecodeFailed);
        } else if length <= read::ANALYSIS_DIGEST_LIMIT as u64 {
            match preparation::prepare_text(&prefix, size, &suffix, cancelled, started) {
                Ok(value) => prepared = Some(value),
                Err(DeviceError::DecodeFailed)
                    if matches!(suffix.as_str(), "txt" | "md" | "json" | "csv" | "xml") =>
                {
                    return Err(DeviceError::DecodeFailed);
                }
                Err(DeviceError::DecodeFailed) => {}
                Err(error) => return Err(error),
            }
        }
        read::check_analysis(cancelled, started)?;
        let result = if let Some(prepared) = prepared {
            file.seek(SeekFrom::Start(0))
                .map_err(|_| DeviceError::Unavailable)?;
            AnalysisInput::Prepared(
                prepared,
                read::analysis_digest(&mut file, length, cancelled, started)?,
            )
        } else {
            AnalysisInput::Metadata(metadata)
        };
        self.root.verify_file(&file, &self.resource)?;
        self.root.open_file(&self.resource)?;
        Ok(result)
    }
}
