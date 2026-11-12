use crate::win::{OwnedHandle, wide};
use std::fs;
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileAttributeTagInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, OPEN_EXISTING,
};

pub fn validate_shared_directories(
    primary_worktree: &Path,
    directories: &[String],
) -> io::Result<()> {
    for relative in directories {
        let source = primary_worktree.join(relative);
        if !source.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{} does not exist; prepare the shared dependency directory in the primary worktree first",
                    source.display()
                ),
            ));
        }
    }
    Ok(())
}

pub fn create_shared_directory_junctions(
    primary_worktree: &Path,
    target_worktree: &Path,
    directories: &[String],
) -> io::Result<Vec<PathBuf>> {
    validate_shared_directories(primary_worktree, directories)?;
    let mut created: Vec<PathBuf> = Vec::new();
    for relative in directories {
        let source = primary_worktree.join(relative).canonicalize()?;
        let destination = target_worktree.join(relative);
        let result = (|| -> io::Result<bool> {
            if fs::symlink_metadata(&destination).is_ok() {
                if is_directory_junction(&destination)? {
                    return Ok(false);
                }
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", destination.display()),
                ));
            }
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            junction::create(&source, &destination)?;
            Ok(true)
        })();
        let created_here = match result {
            Ok(created_here) => created_here,
            Err(error) => {
                for path in created.iter().rev() {
                    let _ = delete_junction(path);
                }
                return Err(error);
            }
        };
        if created_here {
            created.push(destination);
        }
    }
    Ok(created)
}

pub fn remove_shared_directory_junctions(
    worktree: &Path,
    directories: &[String],
) -> io::Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for relative in directories {
        let path = worktree.join(relative);
        if is_directory_junction(&path)? {
            delete_junction(&path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Cannot unlink junction {}: {error}", path.display()),
                )
            })?;
            removed.push(path);
        }
    }
    Ok(removed)
}

// Do not ask FSCTL_GET_REPARSE_POINT about ordinary directories (Windows error 4390).
// Open the link itself so dangling junctions are identified and removable as well.
fn is_directory_junction(path: &Path) -> io::Result<bool> {
    let inspect = || -> io::Result<bool> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Ok(false);
        }
        let encoded = wide(path);
        // SAFETY: encoded is nul-terminated; the returned handle is owned below.
        let handle = OwnedHandle::new(unsafe {
            CreateFileW(
                encoded.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        })?;
        let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: info is writable and the handle remains live for this call.
        if unsafe {
            GetFileInformationByHandleEx(
                handle.raw(),
                FileAttributeTagInfo,
                (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // IO_REPARSE_TAG_MOUNT_POINT (junction), not a symbolic link or other reparse tag.
        Ok(info.ReparseTag == 0xA0000003)
    };
    inspect().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Cannot inspect junction {}: {error}", path.display()),
        )
    })
}

fn delete_junction(path: &Path) -> io::Result<()> {
    junction::delete(path)?;
    // junction::delete clears the reparse point; remove the empty mount-point directory too.
    if path.is_dir() {
        fs::remove_dir(path)?;
    }
    Ok(())
}

pub fn has_shared_directory_junctions(worktree: &Path, directories: &[String]) -> bool {
    directories
        .iter()
        .any(|relative| is_directory_junction(&worktree.join(relative)).unwrap_or(false))
}

pub fn validate_shared_files(primary_worktree: &Path, files: &[String]) -> io::Result<()> {
    for relative in files {
        let source = primary_worktree.join(relative);
        if !source.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} does not exist or is not a file", source.display()),
            ));
        }
    }
    Ok(())
}

pub fn shared_file_contents_match(primary_file: &Path, worktree_file: &Path) -> io::Result<bool> {
    same_contents(primary_file, worktree_file)
}

pub fn relink_shared_file_hardlink(
    primary_worktree: &Path,
    target_worktree: &Path,
    relative: &str,
) -> io::Result<()> {
    validate_shared_files(primary_worktree, &[relative.to_owned()])?;
    let source = primary_worktree.join(relative).canonicalize()?;
    let destination = target_worktree.join(relative);
    if fs::symlink_metadata(&destination).is_ok_and(|metadata| metadata.file_type().is_file())
        && same_file(&source, &destination)?
    {
        return Ok(());
    }
    if let Ok(metadata) = fs::symlink_metadata(&destination)
        && !metadata.file_type().is_file()
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists and is not a file", destination.display()),
        ));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }

    let backup = if destination.exists() {
        let backup =
            destination.with_extension(format!("paralleldev-relink-{}.bak", std::process::id()));
        if fs::symlink_metadata(&backup).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("temporary backup {} already exists", backup.display()),
            ));
        }
        fs::rename(&destination, &backup)?;
        Some(backup)
    } else {
        None
    };

    if let Err(error) = fs::hard_link(&source, &destination) {
        if let Some(backup) = &backup {
            let _ = fs::rename(backup, &destination);
        }
        return Err(error);
    }
    if let Some(backup) = &backup
        && let Err(error) = fs::remove_file(backup)
    {
        let _ = fs::remove_file(&destination);
        let _ = fs::rename(backup, &destination);
        return Err(error);
    }
    Ok(())
}

pub fn create_shared_file_hardlinks(
    primary_worktree: &Path,
    target_worktree: &Path,
    files: &[String],
) -> io::Result<Vec<PathBuf>> {
    validate_shared_files(primary_worktree, files)?;
    let mut created: Vec<(PathBuf, bool)> = Vec::new();
    for relative in files {
        let source = primary_worktree.join(relative).canonicalize()?;
        let destination = target_worktree.join(relative);
        let result = (|| -> io::Result<Option<bool>> {
            let had_existing_file = match fs::symlink_metadata(&destination) {
                Ok(metadata) => {
                    if !metadata.file_type().is_file() {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!("{} already exists and is not a file", destination.display()),
                        ));
                    }
                    if same_file(&source, &destination)? {
                        return Ok(None);
                    }
                    if !same_contents(&source, &destination)? {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!(
                                "{} differs from the selected file in the primary checkout",
                                destination.display()
                            ),
                        ));
                    }
                    true
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }

            let backup = if had_existing_file {
                let backup = destination.with_extension(format!(
                    "paralleldev-{}-{}.bak",
                    std::process::id(),
                    created.len()
                ));
                if fs::symlink_metadata(&backup).is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("temporary backup {} already exists", backup.display()),
                    ));
                }
                fs::rename(&destination, &backup)?;
                Some(backup)
            } else {
                None
            };

            if let Err(error) = fs::hard_link(&source, &destination) {
                if let Some(backup) = &backup {
                    let _ = fs::rename(backup, &destination);
                }
                return Err(error);
            }
            if let Some(backup) = &backup
                && let Err(error) = fs::remove_file(backup)
            {
                let _ = fs::remove_file(&destination);
                let _ = fs::rename(backup, &destination);
                return Err(error);
            }
            Ok(Some(had_existing_file))
        })();
        let created_here = match result {
            Ok(created_here) => created_here,
            Err(error) => {
                for (path, had_existing_file) in created.iter().rev() {
                    let _ = fs::remove_file(path);
                    if *had_existing_file {
                        let relative = path.strip_prefix(target_worktree).unwrap_or(path);
                        let _ = fs::copy(primary_worktree.join(relative), path);
                    }
                }
                return Err(error);
            }
        };
        if let Some(had_existing_file) = created_here {
            created.push((destination, had_existing_file));
        }
    }
    Ok(created.into_iter().map(|(path, _)| path).collect())
}

fn same_contents(left: &Path, right: &Path) -> io::Result<bool> {
    let mut left = fs::File::open(left)?;
    let mut right = fs::File::open(right)?;
    let mut left_buffer = [0_u8; 64 * 1024];
    let mut right_buffer = [0_u8; 64 * 1024];
    loop {
        let left_read = left.read(&mut left_buffer)?;
        let right_read = right.read(&mut right_buffer)?;
        if left_read != right_read || left_buffer[..left_read] != right_buffer[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
}

pub fn remove_shared_file_hardlinks(
    primary_worktree: &Path,
    worktree: &Path,
    files: &[String],
) -> io::Result<Vec<PathBuf>> {
    let mut removed: Vec<PathBuf> = Vec::new();
    for relative in files {
        let source = primary_worktree.join(relative);
        let destination = worktree.join(relative);
        let is_link = match (destination.is_file(), source.is_file()) {
            (true, true) => match same_file(&source, &destination) {
                Ok(is_link) => is_link,
                Err(error) => {
                    restore_hardlinks(primary_worktree, worktree, &removed);
                    return Err(error);
                }
            },
            _ => false,
        };
        if is_link {
            if let Err(error) = fs::remove_file(&destination) {
                restore_hardlinks(primary_worktree, worktree, &removed);
                return Err(error);
            }
            removed.push(destination);
        }
    }
    Ok(removed)
}

fn restore_hardlinks(primary_worktree: &Path, worktree: &Path, removed: &[PathBuf]) {
    for path in removed.iter().rev() {
        if let Ok(relative) = path.strip_prefix(worktree) {
            let _ = fs::hard_link(primary_worktree.join(relative), path);
        }
    }
}

pub fn has_shared_file_hardlinks(
    primary_worktree: &Path,
    worktree: &Path,
    files: &[String],
) -> bool {
    files.iter().any(|relative| {
        same_file(primary_worktree.join(relative), worktree.join(relative)).unwrap_or(false)
    })
}

fn same_file(left: impl AsRef<Path>, right: impl AsRef<Path>) -> io::Result<bool> {
    fn identity(path: &Path) -> io::Result<(u32, u64)> {
        let path = wide(path);
        // SAFETY: path is nul-terminated and the returned handle is owned by OwnedHandle.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        let handle = OwnedHandle::new(handle)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: info is a writable structure and handle remains live for the call.
        if unsafe { GetFileInformationByHandle(handle.raw(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Ok((info.dwVolumeSerialNumber, index))
    }

    Ok(identity(left.as_ref())? == identity(right.as_ref())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempTree(PathBuf);

    impl TempTree {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("ParallelDev-Link-Test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn removal_skips_ordinary_directories_files_and_missing_paths() {
        let temp = TempTree::new();
        fs::create_dir_all(temp.path().join("ordinary")).unwrap();
        fs::write(
            temp.path().join("ordinary/user.txt"),
            b"keep directory contents",
        )
        .unwrap();
        fs::write(temp.path().join("file"), b"keep file").unwrap();
        let paths = vec!["ordinary".into(), "file".into(), "missing".into()];

        assert!(
            remove_shared_directory_junctions(temp.path(), &paths)
                .unwrap()
                .is_empty()
        );
        assert!(!has_shared_directory_junctions(temp.path(), &paths));
        assert_eq!(
            fs::read(temp.path().join("ordinary/user.txt")).unwrap(),
            b"keep directory contents"
        );
        assert_eq!(fs::read(temp.path().join("file")).unwrap(), b"keep file");
    }

    #[test]
    fn removal_handles_mixed_paths_and_dangling_junctions() {
        let temp = TempTree::new();
        let worktree = temp.path().join("worktree");
        let target = temp.path().join("external");
        let missing_target = temp.path().join("deleted-target");
        fs::create_dir_all(worktree.join("ordinary")).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&missing_target).unwrap();
        fs::write(target.join("keep.dll"), b"external data").unwrap();
        junction::create(&target, worktree.join("live")).unwrap();
        junction::create(&missing_target, worktree.join("dangling")).unwrap();
        fs::remove_dir(&missing_target).unwrap();
        let paths = vec![
            "ordinary".into(),
            "missing".into(),
            "live".into(),
            "dangling".into(),
        ];

        assert!(is_directory_junction(&worktree.join("dangling")).unwrap());
        assert_eq!(
            remove_shared_directory_junctions(&worktree, &paths).unwrap(),
            vec![worktree.join("live"), worktree.join("dangling")]
        );
        assert!(worktree.join("ordinary").is_dir());
        assert!(fs::symlink_metadata(worktree.join("live")).is_err());
        assert!(fs::symlink_metadata(worktree.join("dangling")).is_err());
        assert_eq!(fs::read(target.join("keep.dll")).unwrap(), b"external data");
        assert!(
            remove_shared_directory_junctions(&worktree, &paths)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn creating_junction_reports_existing_ordinary_directory_without_changing_it() {
        let temp = TempTree::new();
        let primary = temp.path().join("primary");
        let worktree = temp.path().join("worktree");
        fs::create_dir_all(primary.join("shared")).unwrap();
        fs::create_dir_all(worktree.join("shared")).unwrap();
        fs::write(worktree.join("shared/user.txt"), b"keep").unwrap();
        let error =
            create_shared_directory_junctions(&primary, &worktree, &["shared".into()]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(
            error
                .to_string()
                .contains(&worktree.join("shared").display().to_string())
        );
        assert_eq!(fs::read(worktree.join("shared/user.txt")).unwrap(), b"keep");
    }

    #[test]
    fn creates_and_removes_shared_directory_junction_without_touching_source() {
        let temp = TempTree::new();
        let primary = temp.path().join("primary");
        let worktree = temp.path().join("worktree");
        let relative = vec![r"ThirdParty\Runtime".to_owned()];
        fs::create_dir_all(primary.join(&relative[0])).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(primary.join(&relative[0]).join("runtime.dll"), b"runtime").unwrap();

        let created = create_shared_directory_junctions(&primary, &worktree, &relative).unwrap();

        assert_eq!(created, vec![worktree.join(&relative[0])]);
        assert!(has_shared_directory_junctions(&worktree, &relative));
        assert_eq!(
            fs::read(worktree.join(&relative[0]).join("runtime.dll")).unwrap(),
            b"runtime"
        );
        assert_eq!(
            remove_shared_directory_junctions(&worktree, &relative).unwrap(),
            created
        );
        assert!(!worktree.join(&relative[0]).exists());
        assert!(primary.join(&relative[0]).join("runtime.dll").exists());
    }

    #[test]
    fn failed_directory_link_rolls_back_only_junctions_created_by_the_call() {
        let temp = TempTree::new();
        let primary = temp.path().join("primary");
        let worktree = temp.path().join("worktree");
        let directories = vec!["first".to_owned(), "second".to_owned()];
        fs::create_dir_all(primary.join("first")).unwrap();
        fs::create_dir_all(primary.join("second")).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join("second"), b"user data").unwrap();

        assert!(create_shared_directory_junctions(&primary, &worktree, &directories).is_err());

        assert!(!junction::exists(worktree.join("first")).unwrap());
        assert_eq!(fs::read(worktree.join("second")).unwrap(), b"user data");
    }

    #[test]
    fn links_identical_existing_file_and_unlinks_without_removing_primary() {
        let temp = TempTree::new();
        let primary = temp.path().join("primary");
        let worktree = temp.path().join("worktree");
        let relative = vec![r"Bin\runtime.dll".to_owned()];
        fs::create_dir_all(primary.join("Bin")).unwrap();
        fs::create_dir_all(worktree.join("Bin")).unwrap();
        fs::write(primary.join(&relative[0]), b"runtime-v1").unwrap();
        fs::write(worktree.join(&relative[0]), b"runtime-v1").unwrap();

        let created = create_shared_file_hardlinks(&primary, &worktree, &relative).unwrap();

        assert_eq!(created, vec![worktree.join(&relative[0])]);
        assert!(has_shared_file_hardlinks(&primary, &worktree, &relative));
        assert_eq!(
            remove_shared_file_hardlinks(&primary, &worktree, &relative).unwrap(),
            created
        );
        assert!(!worktree.join(&relative[0]).exists());
        assert_eq!(fs::read(primary.join(&relative[0])).unwrap(), b"runtime-v1");
        assert!(!has_shared_file_hardlinks(&primary, &worktree, &relative));
    }

    #[test]
    fn refuses_different_existing_file_without_modifying_it() {
        let temp = TempTree::new();
        let primary = temp.path().join("primary");
        let worktree = temp.path().join("worktree");
        let relative = vec!["runtime.dll".to_owned()];
        fs::create_dir_all(&primary).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(primary.join(&relative[0]), b"primary version").unwrap();
        fs::write(worktree.join(&relative[0]), b"worktree version").unwrap();

        let result = create_shared_file_hardlinks(&primary, &worktree, &relative);

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(worktree.join(&relative[0])).unwrap(),
            b"worktree version"
        );
        assert!(!has_shared_file_hardlinks(&primary, &worktree, &relative));
    }

    #[test]
    fn failed_file_link_rolls_back_earlier_links_and_preserves_conflict() {
        let temp = TempTree::new();
        let primary = temp.path().join("primary");
        let worktree = temp.path().join("worktree");
        let files = vec!["first.dll".to_owned(), "conflict.dll".to_owned()];
        fs::create_dir_all(&primary).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(primary.join("first.dll"), b"first").unwrap();
        fs::write(primary.join("conflict.dll"), b"primary").unwrap();
        fs::write(worktree.join("conflict.dll"), b"worktree").unwrap();

        assert!(create_shared_file_hardlinks(&primary, &worktree, &files).is_err());

        assert!(!worktree.join("first.dll").exists());
        assert_eq!(
            fs::read(worktree.join("conflict.dll")).unwrap(),
            b"worktree"
        );
        assert!(!has_shared_file_hardlinks(
            &primary,
            &worktree,
            &["first.dll".to_owned()]
        ));
    }
}
