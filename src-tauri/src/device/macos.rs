use super::DeviceError;
use rustix::{
    fd::{AsRawFd, OwnedFd},
    fs::{self, Mode, OFlags},
    io::Errno,
};
use std::path::{Component, Path};

/// The descriptor pins the selected APFS directory object for the lifetime of the grant.
/// Moving the directory does not retarget this descriptor.
pub(super) struct Root {
    _fd: OwnedFd,
}

fn io_error(error: Errno) -> DeviceError {
    match error {
        Errno::ACCESS | Errno::PERM => DeviceError::PermissionDenied,
        Errno::LOOP | Errno::NOTDIR => DeviceError::UnsupportedResource,
        _ => DeviceError::Unavailable,
    }
}

impl Root {
    pub(super) fn open(path: &Path) -> Result<Self, DeviceError> {
        // File Provider roots can contain remote placeholders. Reject these before opening.
        let components: Vec<_> = path.components().collect();
        if components.len() < 3
            || components.len() > 128
            || components[0] != Component::RootDir
            || path.starts_with("/Volumes")
            || path.starts_with("/Network")
            || path.starts_with("/System")
            || path.starts_with("/dev")
            || path == Path::new("/Users/Shared")
            || (path.starts_with("/Users") && components.len() < 4)
            || components.windows(2).any(|pair| {
                matches!(pair, [Component::Normal(parent), Component::Normal(child)]
                    if parent.eq_ignore_ascii_case("Library") &&
                    (child.eq_ignore_ascii_case("CloudStorage") || child.eq_ignore_ascii_case("Mobile Documents")))
            })
        {
            return Err(DeviceError::UnsupportedResource);
        }

        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut fd = fs::open("/", flags, Mode::empty()).map_err(io_error)?;
        for component in &components[1..] {
            let Component::Normal(name) = component else {
                return Err(DeviceError::UnsupportedResource);
            };
            fd = fs::openat(&fd, *name, flags, Mode::empty()).map_err(io_error)?;
            let info = fs::fstat(&fd).map_err(io_error)?;
            // Darwin UF_DATALESS marks a file whose data has not been materialized.
            if info.st_flags & 0x4000_0000 != 0 {
                return Err(DeviceError::UnsupportedResource);
            }
        }
        let volume = fs::fstatfs(&fd).map_err(io_error)?;
        // Darwin MNT_LOCAL is 0x1000. Use only APFS with the local mount flag.
        let fs_name: Vec<_> = volume
            .f_fstypename
            .iter()
            .take_while(|&&byte| byte != 0)
            .map(|&byte| byte as u8)
            .collect();
        if volume.f_flags & 0x1000 == 0 || fs_name != b"apfs" {
            return Err(DeviceError::UnsupportedResource);
        }
        Ok(Self { _fd: fd })
    }
}

pub(super) type Identity = (u64, u64, i64, i64, i64, i64, i64, i64, i64);

fn identity(stat: &fs::Stat) -> Identity {
    (
        stat.st_dev as u64,
        stat.st_ino as u64,
        stat.st_ctime as i64,
        stat.st_ctime_nsec as i64,
        stat.st_size,
        stat.st_mtime as i64,
        stat.st_mtime_nsec as i64,
        stat.st_birthtime as i64,
        stat.st_birthtime_nsec as i64,
    )
}

impl Root {
    pub(super) fn hidden(&self) -> Result<bool, DeviceError> {
        Ok(fs::fstat(&self._fd).map_err(io_error)?.st_flags & libc::UF_HIDDEN != 0)
    }

    pub(super) fn file_hidden(&self, name: &std::ffi::OsStr) -> Result<bool, DeviceError> {
        match fs::statat(&self._fd, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(stat.st_flags & libc::UF_HIDDEN != 0),
            Err(Errno::NOENT) => Err(DeviceError::UnknownFile),
            Err(error) => Err(io_error(error)),
        }
    }

    pub(super) fn visit(
        &self,
        running: &mut impl FnMut() -> bool,
        visit: &mut impl FnMut(super::discovery::Entry) -> bool,
    ) -> Result<(), DeviceError> {
        use super::discovery::Entry;
        use std::os::unix::ffi::OsStrExt;
        let root_stat = fs::fstat(&self._fd).map_err(io_error)?;
        let scan_fd = fs::openat(
            &self._fd,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io_error)?;
        let mut entries = fs::Dir::new(scan_fd).map_err(io_error)?;
        while running() {
            let Some(entry) = entries.read() else { break };
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    if !visit(Entry::Unavailable) {
                        break;
                    }
                    return Err(io_error(error));
                }
            };
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let result = match fs::statat(&self._fd, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat)
                    if fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::RegularFile
                        && stat.st_dev == root_stat.st_dev
                        && stat.st_flags & 0x4000_0000 == 0
                        && stat.st_nlink == 1 =>
                {
                    Entry::File {
                        name: std::ffi::OsStr::from_bytes(name.to_bytes()).to_owned(),
                        size: stat.st_size.try_into().ok(),
                        identity: identity(&stat),
                        hidden: stat.st_flags & libc::UF_HIDDEN != 0,
                    }
                }
                Ok(stat)
                    if fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Directory =>
                {
                    Entry::Directory {
                        name: std::ffi::OsStr::from_bytes(name.to_bytes()).to_owned(),
                        opaque: stat.st_dev != root_stat.st_dev || stat.st_flags & 0x4000_0000 != 0,
                        hidden: stat.st_flags & libc::UF_HIDDEN != 0,
                    }
                }
                Ok(_) => Entry::Skipped,
                Err(_) => Entry::Unavailable,
            };
            if !visit(result) {
                break;
            }
        }
        Ok(())
    }
}

impl Root {
    pub(super) fn open_file(
        &self,
        resource: &super::discovery::Resource,
    ) -> Result<(std::fs::File, u64), DeviceError> {
        if !resource.parents.is_empty() {
            let parent =
                super::mutation::tracked_parent(self, &resource.parents, &resource.parent_proofs)?;
            let mut local = resource.clone();
            local.parents.clear();
            local.parent_proofs.clear();
            return parent.open_file(&local);
        }
        let before = fs::statat(&self._fd, &resource.name, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(
            |error| {
                if error == Errno::NOENT {
                    DeviceError::ResourceChanged
                } else {
                    io_error(error)
                }
            },
        )?;
        Self::require_file(&before, resource)?;
        let fd = fs::openat(
            &self._fd,
            &resource.name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
            Mode::empty(),
        )
        .map_err(|error| {
            if error == Errno::NOENT || error == Errno::LOOP {
                DeviceError::ResourceChanged
            } else {
                io_error(error)
            }
        })?;
        let file = std::fs::File::from(fd);
        let length = self.verify_file(&file, resource)?;
        Ok((file, length))
    }

    fn require_file(
        stat: &fs::Stat,
        resource: &super::discovery::Resource,
    ) -> Result<u64, DeviceError> {
        if fs::FileType::from_raw_mode(stat.st_mode) != fs::FileType::RegularFile
            || stat.st_nlink != 1
            || stat.st_flags & 0x4000_0000 != 0
            || identity(stat) != resource.identity
        {
            return Err(DeviceError::ResourceChanged);
        }
        stat.st_size
            .try_into()
            .map_err(|_| DeviceError::UnsupportedResource)
    }

    pub(super) fn verify_file(
        &self,
        file: &std::fs::File,
        resource: &super::discovery::Resource,
    ) -> Result<u64, DeviceError> {
        if !resource.parents.is_empty() {
            let parent =
                super::mutation::tracked_parent(self, &resource.parents, &resource.parent_proofs)?;
            let mut local = resource.clone();
            local.parents.clear();
            local.parent_proofs.clear();
            return parent.verify_file(file, &local);
        }
        Self::require_file(&fs::fstat(file).map_err(io_error)?, resource)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn accepts_local_directory_and_rejects_symlink_ancestor() {
        let base = Path::new("/private/tmp").join(format!("movroot-{}", uuid::Uuid::new_v4()));
        let actual = base.join("actual");
        std::fs::create_dir_all(actual.join("child")).unwrap();
        let alias = base.join("alias");
        symlink(&actual, &alias).unwrap();
        let accepted = Root::open(&actual).is_ok();
        let rejected = matches!(
            Root::open(&alias.join("child")),
            Err(DeviceError::UnsupportedResource)
        );
        std::fs::remove_dir_all(base).unwrap();
        assert!(accepted);
        assert!(rejected);
    }

    #[test]
    fn exclusive_rename_flags_preserve_occupied_target_and_reject_symlink_ancestors() {
        // These Darwin constants are present in the SDK's sys/stdio.h.
        const RENAME_NOFOLLOW_ANY: u32 = 0x10;
        const RENAME_RESOLVE_BENEATH: u32 = 0x20;
        let base = Path::new("/private/tmp").join(format!("movroot-{}", uuid::Uuid::new_v4()));
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        std::fs::create_dir(&base).unwrap();
        let dir = Fixture(base);
        let workspace = dir.0.join("workspace");
        let outside = dir.0.join("outside");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(workspace.join("source"), b"source").unwrap();
        std::fs::write(workspace.join("occupied"), b"occupied").unwrap();
        symlink(&outside, workspace.join("alias")).unwrap();
        let root = Root::open(&workspace).unwrap();
        let rename = |target: &std::ffi::CStr| {
            let fd = root._fd.as_raw_fd();
            // Both C strings and the pinned root descriptor remain live for the call.
            let status = unsafe {
                libc::renameatx_np(
                    fd,
                    c"source".as_ptr(),
                    fd,
                    target.as_ptr(),
                    libc::RENAME_EXCL | RENAME_NOFOLLOW_ANY | RENAME_RESOLVE_BENEATH,
                )
            };
            if status == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error().raw_os_error().unwrap())
            }
        };
        assert_eq!(rename(c"occupied"), Err(libc::EEXIST));
        assert_eq!(rename(c"alias/target"), Err(libc::ELOOP));
        assert_eq!(
            std::fs::read(workspace.join("occupied")).unwrap(),
            b"occupied"
        );
        assert!(!outside.join("target").exists());
        rename(c"vacant").unwrap();
        assert_eq!(std::fs::read(workspace.join("vacant")).unwrap(), b"source");
        assert!(!workspace.join("source").exists());
    }

    #[test]
    fn enumerates_pinned_directory_and_detects_replacement() {
        let base = Path::new("/private/tmp").join(format!("movroot-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&base).unwrap();
        let filename = "résumé.txt";
        std::fs::write(base.join(filename), b"first").unwrap();
        let root = Root::open(&base).unwrap();
        let key = root.persistent_key().unwrap();
        assert_eq!(key, Root::open(&base).unwrap().persistent_key().unwrap());
        let before = fs::statat(&root._fd, filename, fs::AtFlags::SYMLINK_NOFOLLOW).unwrap();
        let mut entries = fs::Dir::read_from(&root._fd).unwrap();
        assert!(entries.any(|entry| entry.unwrap().file_name().to_bytes() == filename.as_bytes()));
        std::fs::rename(base.join(filename), base.join("previous")).unwrap();
        std::fs::write(base.join(filename), b"second").unwrap();
        let opened = fs::openat(
            &root._fd,
            filename,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .unwrap();
        assert_ne!(before.st_ino, fs::fstat(&opened).unwrap().st_ino);
        std::fs::remove_file(base.join(filename)).unwrap();
        symlink("previous", base.join(filename)).unwrap();
        assert!(matches!(
            fs::openat(
                &root._fd,
                filename,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty()
            ),
            Err(Errno::LOOP)
        ));
        std::fs::remove_dir_all(base).unwrap();
    }
}

impl Root {
    pub(super) fn persistent_key(&self) -> Result<Vec<u8>, DeviceError> {
        let info = fs::fstat(&self._fd).map_err(io_error)?;
        let mut request = libc::attrlist {
            bitmapcount: 5,
            reserved: 0,
            commonattr: 0,
            volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut response = [0_u32; 5];
        // The pinned descriptor and fixed-size attribute buffers remain live for the call.
        let result = unsafe {
            libc::fgetattrlist(
                self._fd.as_raw_fd(),
                (&mut request as *mut libc::attrlist).cast(),
                response.as_mut_ptr().cast(),
                std::mem::size_of_val(&response),
                0,
            )
        };
        if result != 0 || response[0] != 20 || response[1..].iter().all(|part| *part == 0) {
            return Err(DeviceError::Unavailable);
        }
        let mut key = vec![1];
        key.extend(response[1..].iter().flat_map(|word| word.to_ne_bytes()));
        key.extend(info.st_ino.to_le_bytes());
        key.extend(info.st_birthtime.to_le_bytes());
        key.extend(info.st_birthtime_nsec.to_le_bytes());
        Ok(key)
    }
}
pub(super) fn catalog_keys(identity: Identity) -> (Vec<u8>, Vec<u8>) {
    let (_, inode, change, change_ns, size, modified, modified_ns, birth, birth_ns) = identity;
    let mut object = vec![1];
    object.extend(inode.to_le_bytes());
    object.extend(birth.to_le_bytes());
    object.extend(birth_ns.to_le_bytes());
    let mut stamp = vec![1];
    stamp.extend(
        [change, change_ns, size, modified, modified_ns]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    (object, stamp)
}

impl Root {
    pub(super) fn destination_absent(&self, name: &str) -> Result<bool, DeviceError> {
        match fs::statat(&self._fd, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(false),
            Err(Errno::NOENT) => Ok(true),
            Err(error) => Err(io_error(error)),
        }
    }
}

impl Root {
    pub(super) fn probe_destination(
        &self,
        parts: &[&str],
    ) -> Result<super::Destination, DeviceError> {
        use super::Destination;
        let root = fs::fstat(&self._fd).map_err(io_error)?;
        let mut owned = None;
        for (index, part) in parts.iter().enumerate() {
            let parent = owned.as_ref().unwrap_or(&self._fd);
            let info = match fs::statat(parent, *part, fs::AtFlags::SYMLINK_NOFOLLOW) {
                Ok(info) => info,
                Err(Errno::NOENT) => return Ok(Destination::Missing),
                Err(error) => return Err(io_error(error)),
            };
            if info.st_dev != root.st_dev || info.st_flags & 0x4000_0000 != 0 {
                return Err(DeviceError::UnsupportedResource);
            }
            if fs::FileType::from_raw_mode(info.st_mode) != fs::FileType::Directory {
                return if index + 1 == parts.len() {
                    Ok(Destination::Occupied)
                } else {
                    Err(DeviceError::UnsupportedResource)
                };
            }
            let fd = fs::openat(
                parent,
                *part,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io_error)?;
            let actual = fs::fstat(&fd).map_err(io_error)?;
            if actual.st_dev != info.st_dev
                || actual.st_ino != info.st_ino
                || actual.st_flags & 0x4000_0000 != 0
            {
                return Err(DeviceError::ResourceChanged);
            }
            if index + 1 == parts.len() {
                let mut key = vec![1];
                key.extend((actual.st_dev as i64).to_le_bytes());
                key.extend(actual.st_ino.to_le_bytes());
                key.extend(actual.st_birthtime.to_le_bytes());
                key.extend(actual.st_birthtime_nsec.to_le_bytes());
                return Ok(Destination::Directory(key));
            }
            owned = Some(fd);
        }
        Err(DeviceError::InvalidRequest)
    }
}

impl Root {
    pub(super) fn mutation_supported(&self) -> Result<(), DeviceError> {
        let mut request = libc::attrlist {
            bitmapcount: 5,
            reserved: 0,
            commonattr: 0,
            volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_CAPABILITIES,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut response = [0_u32; 9];
        // The result is a length followed by the capabilities and valid arrays.
        let result = unsafe {
            libc::fgetattrlist(
                self._fd.as_raw_fd(),
                (&mut request as *mut libc::attrlist).cast(),
                response.as_mut_ptr().cast(),
                std::mem::size_of_val(&response),
                0,
            )
        };
        let bit = libc::VOL_CAP_INT_RENAME_EXCL;
        if result == 0 && response[0] == 36 && response[2] & response[6] & bit != 0 {
            Ok(())
        } else {
            Err(DeviceError::UnsupportedResource)
        }
    }

    pub(super) fn mutation_resource(
        &self,
        name: &str,
    ) -> Result<Option<super::Resource>, DeviceError> {
        if !crate::organization::model::valid_component(name) {
            return Err(DeviceError::InvalidRequest);
        }
        let info = match fs::statat(&self._fd, name, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(info) => info,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(io_error(error)),
        };
        if info.st_dev != fs::fstat(&self._fd).map_err(io_error)?.st_dev
            || info.st_nlink != 1
            || info.st_flags & 0x4000_0000 != 0
            || fs::FileType::from_raw_mode(info.st_mode) != fs::FileType::RegularFile
        {
            return Err(DeviceError::UnsupportedResource);
        }
        let resource = super::Resource {
            id: uuid::Uuid::nil(),
            name: name.into(),
            parents: Vec::new(),
            parent_proofs: Vec::new(),
            identity: identity(&info),
            size: info.st_size.try_into().ok(),
        };
        let (file, _) = self.open_file(&resource)?;
        exact_leaf(file.as_raw_fd(), name)?;
        Ok(Some(resource))
    }

    pub(super) fn mutation_absent(&self, name: &str) -> Result<bool, DeviceError> {
        if !crate::organization::model::valid_component(name) {
            return Err(DeviceError::InvalidRequest);
        }
        self.destination_absent(name)
    }

    pub(super) fn mutation_rename(
        &self,
        source: &super::Resource,
        anchor: &Root,
        from: &str,
        _destination: Option<&Root>,
        target: &str,
        digest: &[u8; 32],
        cancel: &std::sync::atomic::AtomicBool,
        claim: impl FnOnce() -> bool,
    ) -> Result<(), DeviceError> {
        const RENAME_NOFOLLOW_ANY: u32 = 0x10;
        const RENAME_RESOLVE_BENEATH: u32 = 0x20;
        let (mut file, length) = self.open_file(source)?;
        if super::read::digest_handle(&mut file, length, cancel, std::time::Instant::now())?
            != *digest
        {
            return Err(DeviceError::ResourceChanged);
        }
        if self
            .mutation_resource(source.name.to_str().ok_or(DeviceError::InvalidRequest)?)?
            .is_none_or(|present| present.identity != source.identity)
        {
            return Err(DeviceError::ResourceChanged);
        }
        let from = std::ffi::CString::new(from).map_err(|_| DeviceError::InvalidRequest)?;
        let to = std::ffi::CString::new(target).map_err(|_| DeviceError::InvalidRequest)?;
        self.verify_file(&file, source)?;
        if !claim() {
            return Err(DeviceError::Cancelled);
        }
        let fd = anchor._fd.as_raw_fd();
        // Both validated relative paths are rooted at the pinned descriptor. The live
        // source handle pins its identity for comparison, not its name binding.
        let status = unsafe {
            libc::renameatx_np(
                fd,
                from.as_ptr(),
                fd,
                to.as_ptr(),
                libc::RENAME_EXCL | RENAME_NOFOLLOW_ANY | RENAME_RESOLVE_BENEATH,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EEXIST) => Err(DeviceError::TargetOccupied),
                Some(libc::ENOTSUP | libc::EINVAL) => Err(DeviceError::UnsupportedResource),
                Some(libc::EACCES | libc::EPERM) => Err(DeviceError::PermissionDenied),
                _ => Err(DeviceError::Unavailable),
            }
        }
    }
}

fn exact_leaf(fd: std::os::fd::RawFd, name: &str) -> Result<(), DeviceError> {
    use std::os::unix::ffi::OsStrExt;
    let mut native_path = [0u8; libc::PATH_MAX as usize];
    // The path establishes spelling, never authority or an access path.
    let status = unsafe { libc::fcntl(fd, libc::F_GETPATH, native_path.as_mut_ptr()) };
    if status == 0
        && std::ffi::CStr::from_bytes_until_nul(&native_path)
            .ok()
            .and_then(|v| Path::new(std::ffi::OsStr::from_bytes(v.to_bytes())).file_name())
            .is_some_and(|v| v.as_bytes() == name.as_bytes())
    {
        Ok(())
    } else {
        Err(DeviceError::ResourceChanged)
    }
}

impl Root {
    pub(super) fn discovery_child(&self, name: &str) -> Result<Self, DeviceError> {
        self.mutation_child(name)
    }

    pub(super) fn mutation_child(&self, name: &str) -> Result<Self, DeviceError> {
        let fd = fs::openat(
            &self._fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| {
            if error == Errno::NOENT {
                DeviceError::UnknownFile
            } else {
                io_error(error)
            }
        })?;
        let info = fs::fstat(&fd).map_err(io_error)?;
        if info.st_dev != fs::fstat(&self._fd).map_err(io_error)?.st_dev
            || info.st_flags & 0x4000_0000 != 0
        {
            return Err(DeviceError::UnsupportedResource);
        }
        exact_leaf(fd.as_raw_fd(), name)?;
        let child = Self { _fd: fd };
        let (named_device, named_inode) = {
            let info =
                fs::statat(&self._fd, name, fs::AtFlags::SYMLINK_NOFOLLOW).map_err(io_error)?;
            (info.st_dev, info.st_ino)
        };
        if (info.st_dev, info.st_ino) != (named_device, named_inode) {
            return Err(DeviceError::ResourceChanged);
        }
        Ok(child)
    }

    pub(super) fn mutation_mkdir(&self, name: &str) -> Result<Self, DeviceError> {
        fs::mkdirat(&self._fd, name, Mode::from_bits_truncate(0o777)).map_err(|error| {
            if error == Errno::EXIST {
                DeviceError::TargetOccupied
            } else {
                io_error(error)
            }
        })?;
        self.mutation_child(name)
    }
}
