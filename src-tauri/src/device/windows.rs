use super::DeviceError;
use std::{
    ffi::OsStr,
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem as nt},
    Win32::{Foundation::*, Storage::FileSystem as fs, System::IO::IO_STATUS_BLOCK},
};

const REJECTED_ATTRIBUTES: u32 = fs::FILE_ATTRIBUTE_REPARSE_POINT
    | fs::FILE_ATTRIBUTE_OFFLINE
    | fs::FILE_ATTRIBUTE_RECALL_ON_OPEN
    | fs::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

const SHARING: u32 = fs::FILE_SHARE_READ | fs::FILE_SHARE_WRITE | fs::FILE_SHARE_DELETE;

pub(super) struct Root {
    _handle: OwnedHandle,
}

fn io_error(error: io::Error) -> DeviceError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => DeviceError::PermissionDenied,
        _ => DeviceError::Unavailable,
    }
}

fn attributes(handle: &OwnedHandle) -> Result<u32, DeviceError> {
    let mut info = fs::FILE_ATTRIBUTE_TAG_INFO::default();
    // The live handle is borrowed and the output buffer has the matching fixed layout.
    let succeeded = unsafe {
        fs::GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            fs::FileAttributeTagInfo,
            (&mut info as *mut fs::FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of_val(&info) as u32,
        )
    };
    if succeeded == 0 {
        return Err(io_error(io::Error::last_os_error()));
    }
    if info.FileAttributes & REJECTED_ATTRIBUTES != 0 {
        return Err(DeviceError::UnsupportedResource);
    }
    Ok(info.FileAttributes)
}

fn open_component(
    parent: &OwnedHandle,
    name: &OsStr,
    access: u32,
) -> Result<OwnedHandle, DeviceError> {
    open_component_checked(parent, name, access, false)
}

fn open_component_checked(
    parent: &OwnedHandle,
    name: &OsStr,
    access: u32,
    report_missing: bool,
) -> Result<OwnedHandle, DeviceError> {
    open_component_with_share(parent, name, access, report_missing, SHARING)
}

fn open_component_with_share(
    parent: &OwnedHandle,
    name: &OsStr,
    access: u32,
    report_missing: bool,
    share: u32,
) -> Result<OwnedHandle, DeviceError> {
    open_component_with_disposition(parent, name, access, report_missing, share, nt::FILE_OPEN)
}

fn open_component_with_disposition(
    parent: &OwnedHandle,
    name: &OsStr,
    access: u32,
    report_missing: bool,
    share: u32,
    disposition: u32,
) -> Result<OwnedHandle, DeviceError> {
    let mut name: Vec<u16> = name.encode_wide().collect();
    if name.is_empty()
        || name.len() > 255
        || name == [46]
        || name == [46, 46]
        || name.iter().any(|unit| matches!(*unit, 0 | 47 | 58 | 92))
    {
        return Err(DeviceError::UnsupportedResource);
    }
    let length = (name.len() * size_of::<u16>()) as u16;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let request = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut status_block = IO_STATUS_BLOCK::default();
    let mut child = null_mut();
    // Directory creation is exclusive. Opening an existing entry keeps the
    // no-reparse and no-recall flags, which cannot be combined with FILE_DIRECTORY_FILE.
    let options = if disposition == nt::FILE_CREATE {
        nt::FILE_DIRECTORY_FILE
    } else {
        nt::FILE_OPEN_REPARSE_POINT | nt::FILE_OPEN_NO_RECALL
    };
    // The name and parent remain alive throughout the synchronous call.
    // A successful call transfers one handle to OwnedHandle.
    let status = unsafe {
        nt::NtCreateFile(
            &mut child,
            access | fs::SYNCHRONIZE,
            &request,
            &mut status_block,
            null(),
            0,
            share,
            disposition,
            options | nt::FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status < 0 {
        if status == STATUS_OBJECT_NAME_COLLISION {
            return Err(DeviceError::TargetOccupied);
        }
        if status == STATUS_REPARSE_POINT_ENCOUNTERED {
            return Err(DeviceError::UnsupportedResource);
        }
        // This conversion takes a scalar NTSTATUS and has no pointer arguments.
        let code = unsafe { RtlNtStatusToDosError(status) };
        if report_missing && code == 2 {
            return Err(DeviceError::UnknownFile);
        }
        return Err(io_error(io::Error::from_raw_os_error(code as i32)));
    }
    if child.is_null() || child == INVALID_HANDLE_VALUE {
        return Err(DeviceError::Unavailable);
    }
    // The successful call returned a unique, closeable Win32 handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(child) };
    attributes(&handle)?;
    Ok(handle)
}

impl Root {
    pub(super) fn open(path: &Path) -> Result<Self, DeviceError> {
        let parts: Vec<_> = path.components().collect();
        let [Component::Prefix(prefix), Component::RootDir, rest @ ..] = parts.as_slice() else {
            return Err(DeviceError::UnsupportedResource);
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            return Err(DeviceError::UnsupportedResource);
        };
        if !(2..=128).contains(&rest.len())
            || (matches!(rest.first(), Some(Component::Normal(name)) if name.eq_ignore_ascii_case("Users"))
                && rest.len() < 3)
            || rest.iter().any(|part| matches!(part, Component::Normal(name) if name.to_string_lossy().to_ascii_lowercase().starts_with("onedrive")))
        {
            return Err(DeviceError::UnsupportedResource);
        }
        let drive_name = [u16::from(drive), 58, 92, 0];
        // The four-element path is a NUL-terminated drive root. DRIVE_FIXED is 3.
        if unsafe { fs::GetDriveTypeW(drive_name.as_ptr()) } != 3 {
            return Err(DeviceError::UnsupportedResource);
        }
        // CreateFileW opens only the drive root. Descendants use relative opens.
        let raw = unsafe {
            fs::CreateFileW(
                drive_name.as_ptr(),
                fs::FILE_READ_ATTRIBUTES,
                SHARING,
                null(),
                fs::OPEN_EXISTING,
                fs::FILE_FLAG_BACKUP_SEMANTICS | fs::FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io_error(io::Error::last_os_error()));
        }
        // Ownership is transferred by CreateFileW.
        let mut handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut filesystem = [0_u16; 32];
        // The optional outputs are null. The filesystem output has 32 UTF-16 units.
        let succeeded = unsafe {
            fs::GetVolumeInformationByHandleW(
                handle.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                filesystem.as_mut_ptr(),
                filesystem.len() as u32,
            )
        };
        if succeeded == 0 || !filesystem.starts_with(&[78, 84, 70, 83, 0]) {
            return Err(DeviceError::UnsupportedResource);
        }
        for (index, component) in rest.iter().enumerate() {
            let Component::Normal(name) = component else {
                return Err(DeviceError::UnsupportedResource);
            };
            let access = if index + 1 == rest.len() {
                fs::FILE_READ_ATTRIBUTES | fs::FILE_LIST_DIRECTORY | fs::FILE_TRAVERSE
            } else {
                fs::FILE_READ_ATTRIBUTES
            };
            handle = open_component(&handle, name, access)?;
            if attributes(&handle)? & fs::FILE_ATTRIBUTE_DIRECTORY == 0 {
                return Err(DeviceError::UnsupportedResource);
            }
        }
        Ok(Self { _handle: handle })
    }
}

pub(super) type Identity = ([u8; 16], i64, i64, i64, i64);

impl Root {
    pub(super) fn hidden(&self) -> Result<bool, DeviceError> {
        Ok(attributes(&self._handle)? & fs::FILE_ATTRIBUTE_HIDDEN != 0)
    }

    pub(super) fn file_hidden(&self, name: &OsStr) -> Result<bool, DeviceError> {
        let handle = open_component_checked(&self._handle, name, fs::FILE_READ_ATTRIBUTES, true)?;
        Ok(attributes(&handle)? & fs::FILE_ATTRIBUTE_HIDDEN != 0)
    }

    pub(super) fn visit(
        &self,
        running: &mut impl FnMut() -> bool,
        visit: &mut impl FnMut(super::discovery::Entry) -> bool,
    ) -> Result<(), DeviceError> {
        use super::discovery::Entry;
        use std::{mem::offset_of, os::windows::ffi::OsStringExt};
        let mut buffer = [0_u64; 2048];
        let mut class = fs::FileIdExtdDirectoryRestartInfo;
        while running() {
            // The live directory handle and aligned, writable buffer outlive the call.
            let ok = unsafe {
                fs::GetFileInformationByHandleEx(
                    self._handle.as_raw_handle(),
                    class,
                    buffer.as_mut_ptr().cast(),
                    size_of_val(&buffer) as u32,
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    return Ok(());
                }
                return Err(io_error(error));
            }
            class = fs::FileIdExtdDirectoryInfo;
            let mut offset = 0;
            let capacity = size_of_val(&buffer);
            while running() {
                let header = offset_of!(fs::FILE_ID_EXTD_DIR_INFO, FileName);
                if offset + size_of::<fs::FILE_ID_EXTD_DIR_INFO>() > capacity {
                    return Err(DeviceError::Unavailable);
                }
                // A full record header fits inside the initialized buffer.
                let record = unsafe {
                    buffer
                        .as_ptr()
                        .cast::<u8>()
                        .add(offset)
                        .cast::<fs::FILE_ID_EXTD_DIR_INFO>()
                        .read_unaligned()
                };
                let start = offset + header;
                let end = start
                    .checked_add(record.FileNameLength as usize)
                    .ok_or(DeviceError::Unavailable)?;
                let next = record.NextEntryOffset as usize;
                if start % 2 != 0
                    || end % 2 != 0
                    || end > capacity
                    || (next != 0 && (next < end - offset || next > capacity - offset))
                {
                    return Err(DeviceError::Unavailable);
                }
                // The filename is a checked, aligned UTF-16 slice in the buffer.
                let name = unsafe {
                    std::slice::from_raw_parts(
                        buffer.as_ptr().cast::<u8>().add(start).cast::<u16>(),
                        (end - start) / 2,
                    )
                };
                if name != [46] && name != [46, 46] {
                    let entry = if record.FileAttributes & fs::FILE_ATTRIBUTE_DIRECTORY != 0 {
                        Entry::Directory {
                            name: std::ffi::OsString::from_wide(name),
                            opaque: record.FileAttributes & REJECTED_ATTRIBUTES != 0,
                            hidden: record.FileAttributes & fs::FILE_ATTRIBUTE_HIDDEN != 0,
                        }
                    } else if record.FileAttributes & REJECTED_ATTRIBUTES != 0 {
                        Entry::Skipped
                    } else {
                        Entry::File {
                            name: std::ffi::OsString::from_wide(name),
                            size: record.EndOfFile.try_into().ok(),
                            hidden: record.FileAttributes & fs::FILE_ATTRIBUTE_HIDDEN != 0,
                            identity: (
                                record.FileId.Identifier,
                                record.ChangeTime,
                                record.LastWriteTime,
                                record.EndOfFile,
                                record.CreationTime,
                            ),
                        }
                    };
                    if !visit(entry) {
                        return Ok(());
                    }
                }
                if next == 0 {
                    break;
                }
                offset += next;
            }
        }
        Ok(())
    }
}

fn query<T: Default>(
    handle: HANDLE,
    class: fs::FILE_INFO_BY_HANDLE_CLASS,
) -> Result<T, DeviceError> {
    let mut info = T::default();
    // Callers pair the information class with its fixed Win32 output structure.
    let ok = unsafe {
        fs::GetFileInformationByHandleEx(
            handle,
            class,
            (&mut info as *mut T).cast(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 {
        return Err(io_error(io::Error::last_os_error()));
    }
    Ok(info)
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
        let handle = open_component(
            &self._handle,
            &resource.name,
            fs::FILE_READ_ATTRIBUTES | fs::FILE_READ_DATA,
        )?;
        let file = std::fs::File::from(handle);
        let length = self.verify_file(&file, resource)?;
        Ok((file, length))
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
        let handle = file.as_raw_handle();
        // The File owns the live handle until this method returns.
        if unsafe { fs::GetFileType(handle) } != fs::FILE_TYPE_DISK {
            return Err(DeviceError::UnsupportedResource);
        }
        let tag: fs::FILE_ATTRIBUTE_TAG_INFO = query(handle, fs::FileAttributeTagInfo)?;
        let id: fs::FILE_ID_INFO = query(handle, fs::FileIdInfo)?;
        let root_id: fs::FILE_ID_INFO = query(self._handle.as_raw_handle(), fs::FileIdInfo)?;
        let basic: fs::FILE_BASIC_INFO = query(handle, fs::FileBasicInfo)?;
        let standard: fs::FILE_STANDARD_INFO = query(handle, fs::FileStandardInfo)?;
        if tag.FileAttributes & (REJECTED_ATTRIBUTES | fs::FILE_ATTRIBUTE_DIRECTORY) != 0
            || standard.NumberOfLinks != 1
            || standard.DeletePending
            || standard.Directory
            || id.VolumeSerialNumber != root_id.VolumeSerialNumber
            || (
                id.FileId.Identifier,
                basic.ChangeTime,
                basic.LastWriteTime,
                standard.EndOfFile,
                basic.CreationTime,
            ) != resource.identity
        {
            return Err(DeviceError::ResourceChanged);
        }
        standard
            .EndOfFile
            .try_into()
            .map_err(|_| DeviceError::UnsupportedResource)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn discovers_nested_files_under_pinned_directories() {
        let base = std::env::temp_dir().join(format!("movroot-nested-{}", uuid::Uuid::new_v4()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let nested = base.join("Existing/Client notes/Alpha/Notes");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir(base.join("Launch notes")).unwrap();
        std::fs::write(nested.join("fixture.txt"), b"synthetic").unwrap();

        let root = Root::open(&base).unwrap();
        let mut children = Vec::new();
        for name in ["Existing", "Client notes", "Alpha", "Notes"] {
            let parent = children.last().unwrap_or(&root);
            children.push(
                parent
                    .discovery_child(name)
                    .unwrap_or_else(|error| panic!("could not pin {name}: {error:?}")),
            );
        }
        drop(children);
        let (listing, resources) = super::super::discovery::scan(
            &root,
            &std::sync::atomic::AtomicBool::new(false),
            Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(
            resources.len(),
            1,
            "discovery returned {}",
            serde_json::to_string(&listing).unwrap()
        );
        assert_eq!(
            resources[0].parents,
            ["Existing", "Client notes", "Alpha", "Notes"]
        );
        assert_eq!(root.open_file(&resources[0]).unwrap().1, 9);
        let created = root.mutation_mkdir("Created").unwrap();
        assert_eq!(
            created.persistent_key().unwrap(),
            root.discovery_child("Created")
                .unwrap()
                .persistent_key()
                .unwrap()
        );
        assert!(matches!(
            root.mutation_mkdir("Created"),
            Err(DeviceError::TargetOccupied)
        ));
    }

    fn file_id(handle: &OwnedHandle) -> [u8; 16] {
        let mut info = fs::FILE_ID_INFO::default();
        // The output buffer matches FileIdInfo and the handle remains alive.
        assert_ne!(
            unsafe {
                fs::GetFileInformationByHandleEx(
                    handle.as_raw_handle(),
                    fs::FileIdInfo,
                    (&mut info as *mut fs::FILE_ID_INFO).cast(),
                    size_of_val(&info) as u32,
                )
            },
            0
        );
        info.FileId.Identifier
    }

    fn listed_id(root: &Root, filename: &str) -> [u8; 16] {
        // Use an aligned buffer, and copy unaligned records only after bounding each read.
        let mut buffer = [0_u64; 1024];
        assert_ne!(
            unsafe {
                fs::GetFileInformationByHandleEx(
                    root._handle.as_raw_handle(),
                    fs::FileIdExtdDirectoryRestartInfo,
                    buffer.as_mut_ptr().cast(),
                    size_of_val(&buffer) as u32,
                )
            },
            0
        );
        let mut offset = 0;
        loop {
            assert!(offset + size_of::<fs::FILE_ID_EXTD_DIR_INFO>() <= size_of_val(&buffer));
            let record = unsafe {
                buffer
                    .as_ptr()
                    .cast::<u8>()
                    .add(offset)
                    .cast::<fs::FILE_ID_EXTD_DIR_INFO>()
                    .read_unaligned()
            };
            let start = offset + offset_of!(fs::FILE_ID_EXTD_DIR_INFO, FileName);
            let end = start + record.FileNameLength as usize;
            assert!(start % 2 == 0 && end % 2 == 0 && end <= size_of_val(&buffer));
            let name = unsafe {
                std::slice::from_raw_parts(
                    buffer.as_ptr().cast::<u8>().add(start).cast::<u16>(),
                    (end - start) / 2,
                )
            };
            if name.iter().copied().eq(filename.encode_utf16()) {
                return record.FileId.Identifier;
            }
            assert_ne!(record.NextEntryOffset, 0, "fixture missing from listing");
            offset += record.NextEntryOffset as usize;
        }
    }

    #[test]
    fn relative_open_matches_listing_identity_and_detects_replacement() {
        let path = std::env::temp_dir().join(format!("movroot-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let name = "résumé.txt";
        std::fs::write(path.join(name), b"first").unwrap();
        let root = Root::open(&path).unwrap();
        let moved = path.with_extension("moved");
        let original_id = file_id(&root._handle);
        std::fs::rename(&path, &moved).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("outside.txt"), b"outside").unwrap();
        let replacement_root = Root::open(&path).unwrap();
        assert_ne!(original_id, file_id(&replacement_root._handle));
        assert_eq!(original_id, file_id(&root._handle));
        for rejected in ["..", "../outside.txt", "child:stream", "child\\outside.txt"] {
            assert!(matches!(
                open_component(
                    &root._handle,
                    OsStr::new(rejected),
                    fs::FILE_READ_ATTRIBUTES
                ),
                Err(DeviceError::UnsupportedResource)
            ));
        }
        assert!(
            open_component(
                &root._handle,
                OsStr::new("outside.txt"),
                fs::FILE_READ_ATTRIBUTES
            )
            .is_err()
        );
        let listed = listed_id(&root, name);
        let opened =
            open_component(&root._handle, OsStr::new(name), fs::FILE_READ_ATTRIBUTES).unwrap();
        assert_eq!(listed, file_id(&opened));
        std::fs::rename(moved.join(name), moved.join("previous.txt")).unwrap();
        std::fs::write(moved.join(name), b"second").unwrap();
        let replacement =
            open_component(&root._handle, OsStr::new(name), fs::FILE_READ_ATTRIBUTES).unwrap();
        assert_ne!(listed, file_id(&replacement));
        let junction = moved.join("junction");
        let result = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "could not create synthetic junction"
        );
        assert!(matches!(
            open_component(
                &root._handle,
                OsStr::new("junction"),
                fs::FILE_READ_ATTRIBUTES
            ),
            Err(DeviceError::UnsupportedResource)
        ));
        std::fs::remove_dir(junction).unwrap();
        drop((opened, replacement, root, replacement_root));
        std::fs::remove_dir_all(moved).unwrap();
        std::fs::remove_dir_all(path).unwrap();
    }
}

impl Root {
    pub(super) fn persistent_key(&self) -> Result<Vec<u8>, DeviceError> {
        let handle = self._handle.as_raw_handle();
        let id: fs::FILE_ID_INFO = query(handle, fs::FileIdInfo)?;
        let basic: fs::FILE_BASIC_INFO = query(handle, fs::FileBasicInfo)?;
        let mut key = vec![2];
        key.extend(id.VolumeSerialNumber.to_le_bytes());
        key.extend(id.FileId.Identifier);
        key.extend(basic.CreationTime.to_le_bytes());
        Ok(key)
    }
}
pub(super) fn catalog_keys(identity: Identity) -> (Vec<u8>, Vec<u8>) {
    let (id, change, modified, size, birth) = identity;
    let mut object = vec![2];
    object.extend(id);
    object.extend(birth.to_le_bytes());
    let mut stamp = vec![2];
    stamp.extend(
        [change, modified, size]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    (object, stamp)
}

impl Root {
    pub(super) fn destination_absent(&self, name: &str) -> Result<bool, DeviceError> {
        match open_component_checked(
            &self._handle,
            OsStr::new(name),
            fs::FILE_READ_ATTRIBUTES,
            true,
        ) {
            Ok(_) => Ok(false),
            Err(DeviceError::UnknownFile) => Ok(true),
            Err(error) => Err(error),
        }
    }
}

impl Root {
    pub(super) fn probe_destination(
        &self,
        parts: &[&str],
    ) -> Result<super::Destination, DeviceError> {
        use super::Destination;
        let root: fs::FILE_ID_INFO = query(self._handle.as_raw_handle(), fs::FileIdInfo)?;
        let mut owned = None;
        for (index, part) in parts.iter().enumerate() {
            let parent = owned.as_ref().unwrap_or(&self._handle);
            let handle = match open_component_checked(
                parent,
                OsStr::new(part),
                fs::FILE_READ_ATTRIBUTES | fs::FILE_TRAVERSE,
                true,
            ) {
                Ok(handle) => handle,
                Err(DeviceError::UnknownFile) => return Ok(Destination::Missing),
                Err(error) => return Err(error),
            };
            let info: fs::FILE_ID_INFO = query(handle.as_raw_handle(), fs::FileIdInfo)?;
            if info.VolumeSerialNumber != root.VolumeSerialNumber {
                return Err(DeviceError::UnsupportedResource);
            }
            if attributes(&handle)? & fs::FILE_ATTRIBUTE_DIRECTORY == 0 {
                return if index + 1 == parts.len() {
                    Ok(Destination::Occupied)
                } else {
                    Err(DeviceError::UnsupportedResource)
                };
            }
            if index + 1 == parts.len() {
                let basic: fs::FILE_BASIC_INFO = query(handle.as_raw_handle(), fs::FileBasicInfo)?;
                let mut key = vec![2];
                key.extend(info.VolumeSerialNumber.to_le_bytes());
                key.extend(info.FileId.Identifier);
                key.extend(basic.CreationTime.to_le_bytes());
                return Ok(Destination::Directory(key));
            }
            owned = Some(handle);
        }
        Err(DeviceError::InvalidRequest)
    }
}

impl Root {
    pub(super) fn mutation_supported(&self) -> Result<(), DeviceError> {
        let attrs = attributes(&self._handle)?;
        if attrs & fs::FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(DeviceError::UnsupportedResource);
        }
        Ok(())
    }

    pub(super) fn mutation_resource(
        &self,
        name: &str,
    ) -> Result<Option<super::Resource>, DeviceError> {
        if !crate::organization::model::valid_component(name) {
            return Err(DeviceError::InvalidRequest);
        }
        let handle = match open_component_checked(
            &self._handle,
            OsStr::new(name),
            fs::FILE_READ_ATTRIBUTES,
            true,
        ) {
            Ok(handle) => handle,
            Err(DeviceError::UnknownFile) => return Ok(None),
            Err(error) => return Err(error),
        };
        let id: fs::FILE_ID_INFO = query(handle.as_raw_handle(), fs::FileIdInfo)?;
        let basic: fs::FILE_BASIC_INFO = query(handle.as_raw_handle(), fs::FileBasicInfo)?;
        let standard: fs::FILE_STANDARD_INFO = query(handle.as_raw_handle(), fs::FileStandardInfo)?;
        let resource = super::Resource {
            id: uuid::Uuid::nil(),
            name: name.into(),
            parents: Vec::new(),
            parent_proofs: Vec::new(),
            identity: (
                id.FileId.Identifier,
                basic.ChangeTime,
                basic.LastWriteTime,
                standard.EndOfFile,
                basic.CreationTime,
            ),
            size: standard.EndOfFile.try_into().ok(),
        };
        let file = std::fs::File::from(handle);
        self.verify_file(&file, &resource)?;
        exact_leaf(file.as_raw_handle(), name)?;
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
        resource: &super::Resource,
        _anchor: &Root,
        _from: &str,
        destination: Option<&Root>,
        target: &str,
        digest: &[u8; 32],
        cancel: &std::sync::atomic::AtomicBool,
        claim: impl FnOnce() -> bool,
    ) -> Result<(), DeviceError> {
        let mut file = std::fs::File::from(open_component_with_share(
            &self._handle,
            &resource.name,
            fs::FILE_READ_ATTRIBUTES | fs::FILE_READ_DATA | fs::DELETE,
            false,
            fs::FILE_SHARE_READ,
        )?);
        let length = self.verify_file(&file, resource)?;
        if super::read::digest_handle(&mut file, length, cancel, std::time::Instant::now())?
            != *digest
        {
            return Err(DeviceError::ResourceChanged);
        }
        self.verify_file(&file, resource)?;
        let name: Vec<u16> = target
            .rsplit('/')
            .next()
            .unwrap_or(target)
            .encode_utf16()
            .collect();
        let name_bytes = name.len() * size_of::<u16>();
        let bytes = size_of::<nt::FILE_RENAME_INFORMATION>() + name_bytes;
        let mut storage = vec![0u64; bytes.div_ceil(size_of::<u64>())];
        let header = storage.as_mut_ptr().cast::<nt::FILE_RENAME_INFORMATION>();
        // The aligned, zeroed buffer leaves ReplaceIfExists and RootDirectory
        // zero. A single leaf renames within the source handle's directory.
        unsafe {
            (*header).RootDirectory =
                destination.map_or(null_mut(), |root| root._handle.as_raw_handle());
            (*header).FileNameLength = name_bytes as u32;
            let dst = std::ptr::addr_of_mut!((*header).FileName).cast::<u16>();
            std::ptr::copy_nonoverlapping(name.as_ptr(), dst, name.len());
        }
        if !claim() {
            return Err(DeviceError::Cancelled);
        }
        let mut result = IO_STATUS_BLOCK::default();
        // Source handle and variable-length input storage remain live.
        let status = unsafe {
            nt::NtSetInformationFile(
                file.as_raw_handle(),
                &mut result,
                header.cast(),
                bytes as u32,
                nt::FileRenameInformation,
            )
        };
        if status == STATUS_OBJECT_NAME_COLLISION {
            return Err(DeviceError::TargetOccupied);
        }
        if status < 0 {
            // NTSTATUS conversion consumes no pointers.
            return Err(io_error(io::Error::from_raw_os_error(unsafe {
                RtlNtStatusToDosError(status)
            } as i32)));
        }
        Ok(())
    }
}

fn exact_leaf(handle: HANDLE, name: &str) -> Result<(), DeviceError> {
    let mut native_path = vec![0u16; 32768];
    // Absolute text is used as spelling evidence only, never for access.
    let length = unsafe {
        fs::GetFinalPathNameByHandleW(
            handle,
            native_path.as_mut_ptr(),
            native_path.len() as u32,
            fs::FILE_NAME_NORMALIZED | fs::VOLUME_NAME_NONE,
        )
    } as usize;
    let exact = length > 0
        && length < native_path.len()
        && native_path[..length]
            .rsplit(|unit| *unit == u16::from(b'\\'))
            .next()
            .is_some_and(|leaf| leaf.iter().copied().eq(name.encode_utf16()));
    if !exact {
        return Err(DeviceError::ResourceChanged);
    }
    Ok(())
}

impl Root {
    fn directory_child(
        &self,
        name: &str,
        disposition: u32,
        access: u32,
    ) -> Result<Self, DeviceError> {
        let handle = open_component_with_disposition(
            &self._handle,
            OsStr::new(name),
            fs::FILE_READ_ATTRIBUTES | fs::FILE_TRAVERSE | access,
            true,
            fs::FILE_SHARE_READ | fs::FILE_SHARE_WRITE,
            disposition,
        )?;
        let root: fs::FILE_ID_INFO = query(self._handle.as_raw_handle(), fs::FileIdInfo)?;
        let actual: fs::FILE_ID_INFO = query(handle.as_raw_handle(), fs::FileIdInfo)?;
        if root.VolumeSerialNumber != actual.VolumeSerialNumber
            || attributes(&handle)? & fs::FILE_ATTRIBUTE_DIRECTORY == 0
        {
            return Err(DeviceError::UnsupportedResource);
        }
        exact_leaf(handle.as_raw_handle(), name)?;
        Ok(Self { _handle: handle })
    }

    pub(super) fn discovery_child(&self, name: &str) -> Result<Self, DeviceError> {
        self.directory_child(name, nt::FILE_OPEN, fs::FILE_LIST_DIRECTORY)
    }

    pub(super) fn mutation_child(&self, name: &str) -> Result<Self, DeviceError> {
        self.directory_child(name, nt::FILE_OPEN, 0)
    }

    pub(super) fn mutation_mkdir(&self, name: &str) -> Result<Self, DeviceError> {
        self.directory_child(name, nt::FILE_CREATE, 0)
    }
}
