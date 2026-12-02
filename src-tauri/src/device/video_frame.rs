use super::{
    CatalogResource, DeviceError,
    preparation::{AnalysisInput, Content, Coverage, Prepared},
    read,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, c_char},
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt, fs::OpenOptionsExt},
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::Instant,
};
use uuid::Uuid;

const FRAME_LIMIT: usize = 1024 * 1024;

unsafe extern "C" {
    fn movroot_video_frame(path: *const c_char, output: *mut u8, capacity: usize) -> usize;
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl CatalogResource {
    pub(crate) fn prepare_video_frame(
        &self,
        extension: &str,
        cancelled: &AtomicBool,
    ) -> Result<AnalysisInput, DeviceError> {
        if !matches!(extension, "mov" | "mp4" | "m4v") {
            return Err(DeviceError::UnsupportedResource);
        }
        let started = Instant::now();
        super::discovery::check_file(&self.root, &self.resource)?;
        let (mut input, length) = self.root.open_file(&self.resource)?;
        if length == 0 || length > read::VIDEO_DIGEST_LIMIT as u64 {
            return Err(DeviceError::LimitExceeded);
        }
        let timeout = read::video_analysis_timeout(length);
        let path = std::env::temp_dir().join(format!("movroot-frame-{}", Uuid::new_v4()));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| DeviceError::Unavailable)?;
        let scratch = Scratch(path);
        let path = scratch.0.join(format!("clip.{extension}"));
        let mut copy = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| DeviceError::Unavailable)?;
        let mut digest = Sha256::new();
        let mut remaining = length as usize;
        let mut buffer = [0; 32 * 1024];
        while remaining > 0 {
            read::check(cancelled, started, timeout)?;
            let count = remaining.min(buffer.len());
            input
                .read_exact(&mut buffer[..count])
                .map_err(|_| DeviceError::ResourceChanged)?;
            copy.write_all(&buffer[..count])
                .map_err(|_| DeviceError::Unavailable)?;
            digest.update(&buffer[..count]);
            remaining -= count;
        }
        drop(copy);
        self.root.verify_file(&input, &self.resource)?;
        self.root.open_file(&self.resource)?;
        read::check(cancelled, started, timeout)?;
        let name =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| DeviceError::Unavailable)?;
        let mut bytes = vec![0; FRAME_LIMIT];
        // Both buffers stay live for this call. The native decoder only writes
        // to the output after successful completion on the calling thread.
        let count = unsafe { movroot_video_frame(name.as_ptr(), bytes.as_mut_ptr(), bytes.len()) };
        read::check(cancelled, started, timeout)?;
        self.root.verify_file(&input, &self.resource)?;
        self.root.open_file(&self.resource)?;
        if count == 0 || count > bytes.len() {
            return Err(DeviceError::DecodeFailed);
        }
        bytes.truncate(count);
        Ok(AnalysisInput::Prepared(
            Prepared {
                format: "jpeg",
                content: Content::Image {
                    mime: "image/jpeg",
                    bytes,
                },
                coverage: Coverage::VideoFrame {
                    source_bytes: length as usize,
                    transmitted_bytes: count,
                },
            },
            digest.finalize().into(),
        ))
    }
}
