use super::{DeviceError, Root, discovery::Resource};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(super) const ANALYSIS_DIGEST_LIMIT: usize = 64 * 1024 * 1024;
pub(super) const VIDEO_DIGEST_LIMIT: usize = 256 * 1024 * 1024;

pub(super) fn analysis_digest_limit(name: &std::ffi::OsStr) -> usize {
    if cfg!(target_os = "macos")
        && std::path::Path::new(name)
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| {
                ["mov", "mp4", "m4v"]
                    .iter()
                    .any(|value| extension.eq_ignore_ascii_case(value))
            })
    {
        VIDEO_DIGEST_LIMIT
    } else {
        ANALYSIS_DIGEST_LIMIT
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReadMode {
    #[cfg(test)]
    Content,
    ImagePreview,
}

pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(3);
const ANALYSIS_TIMEOUT: Duration = Duration::from_secs(6);

pub(super) fn video_analysis_timeout(length: u64) -> Duration {
    if length > ANALYSIS_DIGEST_LIMIT as u64 {
        Duration::from_secs(15)
    } else {
        ANALYSIS_TIMEOUT
    }
}

pub(super) fn check_analysis(cancel: &AtomicBool, started: Instant) -> Result<(), DeviceError> {
    check(cancel, started, ANALYSIS_TIMEOUT)
}

pub(super) fn check(
    cancel: &AtomicBool,
    started: Instant,
    timeout: Duration,
) -> Result<(), DeviceError> {
    if cancel.load(Ordering::Acquire) {
        return Err(DeviceError::Cancelled);
    }
    if started.elapsed() >= timeout {
        return Err(DeviceError::LimitExceeded);
    }
    Ok(())
}

pub(super) fn read(
    root: &Root,
    resource: &Resource,
    max_bytes: usize,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<Vec<u8>, DeviceError> {
    check(cancel, started, READ_TIMEOUT)?;
    let (mut file, length) = root.open_file(resource)?;
    if length > max_bytes as u64 {
        return Err(DeviceError::LimitExceeded);
    }
    let bytes = read_bounded(&mut file, max_bytes, cancel, started)?;
    root.verify_file(&file, resource)?;
    check(cancel, started, READ_TIMEOUT)?;
    Ok(bytes)
}

pub(super) fn content_digest(
    root: &Root,
    resource: &Resource,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<[u8; 32], DeviceError> {
    verified_digest(root, resource, cancel, started, MAX_BYTES, READ_TIMEOUT)
}

pub(super) fn analysis_content_digest(
    root: &Root,
    resource: &Resource,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<[u8; 32], DeviceError> {
    let limit = analysis_digest_limit(&resource.name);
    let timeout = if limit == VIDEO_DIGEST_LIMIT {
        video_analysis_timeout(resource.size.unwrap_or(limit as u64))
    } else {
        ANALYSIS_TIMEOUT
    };
    verified_digest(root, resource, cancel, started, limit, timeout)
}

fn verified_digest(
    root: &Root,
    resource: &Resource,
    cancel: &AtomicBool,
    started: Instant,
    limit: usize,
    timeout: Duration,
) -> Result<[u8; 32], DeviceError> {
    check(cancel, started, timeout)?;
    let (mut file, length) = root.open_file(resource)?;
    if length > limit as u64 {
        return Err(DeviceError::LimitExceeded);
    }
    let digest = digest(&mut file, length, cancel, started, timeout)?;
    root.verify_file(&file, resource)?;
    root.open_file(resource)?;
    check(cancel, started, timeout)?;
    Ok(digest)
}

pub(super) fn digest_handle(
    file: &mut std::fs::File,
    length: u64,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<[u8; 32], DeviceError> {
    if length > MAX_BYTES as u64 {
        return Err(DeviceError::LimitExceeded);
    }
    digest(file, length, cancel, started, READ_TIMEOUT)
}

pub(super) fn analysis_digest(
    file: &mut std::fs::File,
    length: u64,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<[u8; 32], DeviceError> {
    if length > ANALYSIS_DIGEST_LIMIT as u64 {
        return Err(DeviceError::LimitExceeded);
    }
    digest(file, length, cancel, started, ANALYSIS_TIMEOUT)
}

fn digest(
    file: &mut std::fs::File,
    length: u64,
    cancel: &AtomicBool,
    started: Instant,
    timeout: Duration,
) -> Result<[u8; 32], DeviceError> {
    let mut hash = Sha256::new();
    let mut bytes = 0;
    read_chunks(file, length as usize, cancel, started, timeout, |chunk| {
        hash.update(chunk);
        bytes += chunk.len();
        Ok(())
    })?;
    if bytes as u64 != length {
        return Err(DeviceError::ResourceChanged);
    }
    Ok(hash.finalize().into())
}

fn read_bounded(
    file: &mut impl Read,
    max_bytes: usize,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<Vec<u8>, DeviceError> {
    let mut bytes = Vec::new();
    read_chunks(file, max_bytes, cancel, started, READ_TIMEOUT, |chunk| {
        if bytes.capacity() - bytes.len() < chunk.len() {
            let next = (bytes.capacity() * 2)
                .max(bytes.len() + chunk.len())
                .min(max_bytes);
            bytes
                .try_reserve_exact(next - bytes.len())
                .map_err(|_| DeviceError::LimitExceeded)?;
        }
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(bytes)
}

fn read_chunks(
    file: &mut impl Read,
    max_bytes: usize,
    cancel: &AtomicBool,
    started: Instant,
    timeout: Duration,
    mut consume: impl FnMut(&[u8]) -> Result<(), DeviceError>,
) -> Result<(), DeviceError> {
    let mut total = 0;
    let mut chunk = [0; 32 * 1024];
    loop {
        check(cancel, started, timeout)?;
        let limit = chunk.len().min(max_bytes - total + 1);
        let count = match file.read(&mut chunk[..limit]) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(DeviceError::Unavailable),
        };
        if count > max_bytes - total {
            return Err(DeviceError::LimitExceeded);
        }
        total += count;
        consume(&chunk[..count])?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_read_rejects_overflow_and_returns_exact_bytes() {
        let flag = AtomicBool::new(false);
        let now = Instant::now();
        let sample = [0, 255, 17, 128];
        assert_eq!(
            read_bounded(&mut sample.as_slice(), 4, &flag, now).unwrap(),
            sample
        );
        assert_eq!(
            read_bounded(&mut sample.as_slice(), 3, &flag, now),
            Err(DeviceError::LimitExceeded)
        );
        flag.store(true, Ordering::Release);
        assert_eq!(
            read_bounded(&mut sample.as_slice(), 4, &flag, now),
            Err(DeviceError::Cancelled)
        );
    }
}
