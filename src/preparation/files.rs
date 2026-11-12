use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub fn is_link(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
pub fn checked(root: &Path, relative_path: &str, allow_leaf_link: bool) -> PrepResult<PathBuf> {
    let rel = relative(relative_path)?;
    // Check ancestors of the root too: a selected checkout through a junction
    // must not turn an apparently contained destination into an external write.
    for ancestor in root.ancestors() {
        if is_link(ancestor)? {
            return Err(format!("Path crosses a junction/symlink: {}", ancestor.display()).into());
        }
    }
    let mut path = root.to_path_buf();
    let count = rel.components().count();
    for (i, part) in rel.components().enumerate() {
        path.push(part);
        if is_link(&path)? && !(allow_leaf_link && i + 1 == count) {
            return Err(format!("Path crosses a junction/symlink: {}", path.display()).into());
        }
    }
    Ok(path)
}
pub fn fingerprint(path: &Path) -> PrepResult<String> {
    if is_link(path)? {
        if junction::exists(path)? {
            return Ok(format!("junction:{}", key(&junction::get_target(path)?)));
        }
        return Err(format!("Unsupported reparse point: {}", path.display()).into());
    }
    if path.is_file() {
        let mut file = fs::File::open(path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
        }
        return Ok(format!("file:{:x}", digest.finalize()));
    }
    if path.is_dir() {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        let mut digest = Sha256::new();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            relative(&name)?;
            if is_link(&entry.path())? {
                return Err(format!(
                    "Directory contains a reparse point: {}",
                    entry.path().display()
                )
                .into());
            }
            let signature = fingerprint(&entry.path())?;
            digest.update((name.len() as u64).to_le_bytes());
            digest.update(name.as_bytes());
            digest.update(signature.as_bytes());
        }
        return Ok(format!("dir:{:x}", digest.finalize()));
    }
    Ok("missing".into())
}
fn matches(name: &str, patterns: &[String]) -> bool {
    let name = name.to_ascii_lowercase();
    patterns.iter().any(|p| match p.as_str() {
        "*.dll" => name.ends_with(".dll"),
        "*.so" => name.ends_with(".so"),
        "*.so.*" => name.contains(".so."),
        _ => false,
    })
}
fn expand(
    source: &Path,
    destination: &Path,
    patterns: &[String],
    mode: Placement,
    output: &mut Vec<(PathBuf, PathBuf)>,
) -> PrepResult<()> {
    if is_link(source)? {
        return Err(format!("Source is a junction/symlink: {}", source.display()).into());
    }
    if mode == Placement::Junction
        || source.is_file()
        || (patterns.is_empty() && (is_link(destination)? || destination.is_file()))
    {
        output.push((source.into(), destination.into()));
        return Ok(());
    }
    if !source.is_dir() {
        return Err(format!("Source does not exist: {}", source.display()).into());
    }
    let mut entries = fs::read_dir(source)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    if entries.is_empty() && patterns.is_empty() {
        output.push((source.into(), destination.into()));
    }
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        relative(&name)?;
        if !patterns.is_empty() {
            if entry.file_type()?.is_file() && matches(&name, patterns) {
                output.push((entry.path(), destination.join(&name)));
            }
        } else {
            expand(&entry.path(), &destination.join(&name), &[], mode, output)?;
        }
    }
    Ok(())
}

pub struct PlacementContext<'a> {
    pub worktree: &'a Path,
    pub primary: &'a Path,
    pub dependencies: Option<&'a Path>,
    pub dependencies_repository: &'a Path,
    pub git: &'a crate::git::GitRunner,
    pub approval: Option<&'a str>,
    pub record: &'a mut PreparationRecord,
    pub state_root: &'a Path,
    pub claimed: &'a mut BTreeMap<String, String>,
    pub hardlink: fn(&Path, &Path) -> io::Result<()>,
}
impl PlacementContext<'_> {
    pub fn apply(&mut self, rule: &FileRule) -> PrepResult<Vec<String>> {
        let root = match rule.source {
            Source::Primary => self.primary,
            Source::Environment => self.worktree,
            Source::Dependencies => self
                .dependencies
                .ok_or("Dependencies checkout is unavailable")?,
        };
        let source = checked(root, &rule.from, false)?;
        let destination = checked(self.worktree, &rule.to, true)?;
        if overlap(&key(&source), &key(&destination)) {
            return Err("Source and destination must not overlap".into());
        }
        self.git
            .protect_submodules(self.primary, self.worktree, std::slice::from_ref(&rule.to))?;
        if rule.source != Source::Dependencies {
            self.git
                .protect_submodules(root, root, std::slice::from_ref(&rule.from))?;
        }
        let mut entries = Vec::new();
        expand(
            &source,
            &destination,
            &rule.patterns,
            rule.mode,
            &mut entries,
        )?;
        if entries.is_empty() {
            return Err(format!("No files match rule {}", rule.name).into());
        }
        let mut warnings = Vec::new();
        for (source, destination) in entries {
            // An empty source directory merges into an existing directory
            // without replacing any of its existing contents.
            if rule.mode != Placement::Junction
                && source.is_dir()
                && destination.is_dir()
                && !is_link(&destination)?
            {
                continue;
            }
            let logical_source = if rule.source == Source::Dependencies {
                self.dependencies_repository
                    .join(source.strip_prefix(root)?)
            } else {
                source.clone()
            };
            let rel = destination
                .strip_prefix(self.worktree)?
                .to_string_lossy()
                .into_owned();
            checked(self.worktree, &rel, true)?;
            // Directory expansion can meet an existing junction at a parent.
            // checked() rejects this before reading or writing any child.
            let desired = if rule.mode == Placement::Junction {
                if !source.is_dir() {
                    return Err("A junction source must be a directory".into());
                }
                format!("junction:{}", key(&source.canonicalize()?))
            } else {
                fingerprint(&source)?
            };
            let current = fingerprint(&destination)?;
            let file_key = key(Path::new(&rel));
            if self.claimed.iter().any(|(path, signature)| {
                path != &file_key
                    && overlap(path, &file_key)
                    && (!signature.starts_with("dir:") || rule.mode == Placement::Junction)
            }) {
                return Err(format!("File rules have overlapping outputs at {rel}; resolve this collision in Settings").into());
            }
            if let Some(previous) = self.claimed.get(&file_key)
                && previous != &desired
            {
                return Err(format!("File rules produce different contents for {rel}; resolve this collision in Settings").into());
            }
            self.claimed.insert(file_key.clone(), desired.clone());
            if current == desired
                && (rule.mode != Placement::Hardlink || same_file(&source, &destination)?)
            {
                self.record.files.insert(
                    file_key,
                    ManagedFile {
                        fingerprint: current,
                        mode: rule.mode,
                        source: logical_source,
                    },
                );
                self.record.save(self.state_root, self.worktree)?;
                continue;
            }
            let unchanged_managed = self
                .record
                .files
                .get(&file_key)
                .is_some_and(|f| f.fingerprint == current);
            let token = hash(
                format!(
                    "{}\0{}\0{}\0{}\0{:?}",
                    key(&logical_source),
                    key(&destination),
                    desired,
                    current,
                    rule.mode
                )
                .as_bytes(),
            );
            if current != "missing"
                && current != desired
                && !unchanged_managed
                && self.approval != Some(token.as_str())
            {
                self.record.conflict = Some(Conflict {
                    source: logical_source,
                    destination,
                    token,
                });
                return Err("Confirmation required before replacing existing content".into());
            }
            // Persist backup intent before moving anything. Backups have unique
            // names and remain recoverable even if the process is interrupted.
            let backup = if current != "missing" {
                let parent = self.worktree.parent().ok_or("Worktree has no parent")?;
                let backup_root = parent
                    .join(format!(".ParallelDev-backups-{}", &id(self.worktree)[..12]))
                    .join(&self.record.run_id);
                let backup_rel = format!(
                    "{}-{}",
                    self.record.backups.len(),
                    &hash(rel.as_bytes())[..16]
                );
                let backup = checked(&backup_root, &backup_rel, false)?;
                fs::create_dir_all(&backup_root)?;
                self.record.backups.push(backup.clone());
                self.record.save(self.state_root, self.worktree)?;
                fs::write(
                    backup.with_extension("restore.txt"),
                    format!(
                        "Original: {}\nBackup: {}\nStop the environment. Move the current destination aside, then move this backup to the original path. Junction backups are links, do not recursively copy/delete their targets.\n",
                        destination.display(),
                        backup.display()
                    ),
                )?;
                fs::rename(&destination, &backup)?;
                Some(backup)
            } else {
                None
            };
            let actual = (|| -> PrepResult<Placement> {
                checked(self.worktree, &rel, false)?;
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent)?;
                }
                if rule.mode == Placement::Junction {
                    junction::create(&source, &destination)?;
                    return Ok(Placement::Junction);
                }
                if source.is_dir() {
                    let temporary = destination.with_file_name(format!(
                        ".ParallelDev-{}-{}.tmp",
                        self.record.run_id,
                        &hash(rel.as_bytes())[..12]
                    ));
                    fs::create_dir(&temporary)?;
                    let result = copy_directory_contents(&source, &temporary).and_then(|()| {
                        fs::rename(&temporary, &destination)?;
                        Ok(())
                    });
                    if result.is_err() && temporary.exists() {
                        let _ = remove_staging_directory(&temporary);
                    }
                    result?;
                    return Ok(Placement::Copy);
                }
                if rule.mode == Placement::Hardlink {
                    match (self.hardlink)(&source, &destination) {
                        Ok(()) => return Ok(Placement::Hardlink),
                        Err(error) => warnings.push(format!(
                            "{}: hardlink failed ({error}), copied instead",
                            destination.display()
                        )),
                    }
                }
                // Stage a complete copy in the same directory before publishing.
                let temporary = destination.with_file_name(format!(
                    ".ParallelDev-{}-{}.tmp",
                    self.record.run_id,
                    &hash(rel.as_bytes())[..12]
                ));
                let mut output = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temporary)?;
                let result = (|| -> io::Result<()> {
                    let mut input = fs::File::open(&source)?;
                    io::copy(&mut input, &mut output)?;
                    output.sync_all()?;
                    drop(output);
                    fs::rename(&temporary, &destination)
                })();
                if result.is_err() {
                    let _ = fs::remove_file(&temporary);
                }
                result?;
                Ok(Placement::Copy)
            })();
            match actual {
                Ok(mode) => {
                    self.record.files.insert(
                        file_key,
                        ManagedFile {
                            fingerprint: fingerprint(&destination)?,
                            mode,
                            source: logical_source,
                        },
                    );
                    self.record.save(self.state_root, self.worktree)?;
                }
                Err(error) => {
                    if let Some(backup) = backup {
                        fs::rename(&backup, &destination).map_err(|restore| {
                            format!(
                                "{error}; restore failed: {restore}; backup at {}",
                                backup.display()
                            )
                        })?;
                    }
                    return Err(error);
                }
            }
        }
        Ok(warnings)
    }
}

fn copy_directory(source: &Path, destination: &Path) -> PrepResult<()> {
    if is_link(source)? {
        return Err("Refusing to copy a reparse point".into());
    }
    fs::create_dir(destination)?;
    copy_directory_contents(source, destination)
}
fn copy_directory_contents(source: &Path, destination: &Path) -> PrepResult<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        relative(&name)?;
        if is_link(&entry.path())? {
            return Err("Refusing to copy a reparse point".into());
        }
        let target = destination.join(name);
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
fn remove_staging_directory(path: &Path) -> PrepResult<()> {
    if is_link(path)? {
        return Err("Staging directory unexpectedly became a reparse point".into());
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if is_link(&entry.path())? {
            return Err("Staging directory contains an unexpected reparse point".into());
        }
        if entry.file_type()?.is_dir() {
            remove_staging_directory(&entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    fs::remove_dir(path)?;
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let info = |path: &Path| -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let path = crate::win::wide(path);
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
        let handle = crate::win::OwnedHandle::new(handle)?;
        let mut info = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(handle.raw(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    };
    if !a.is_file() || !b.is_file() {
        return Ok(false);
    }
    let a = info(a)?;
    let b = info(b)?;
    Ok(a.dwVolumeSerialNumber == b.dwVolumeSerialNumber
        && a.nFileIndexHigh == b.nFileIndexHigh
        && a.nFileIndexLow == b.nFileIndexLow)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_restores_backup_on_failure_and_records_hardlink_fallback() {
        let root = std::env::temp_dir().join(format!(
            "ParallelDev file safety {}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let primary = root.join("Primary");
        let worktree = root.join("Worktree");
        let state = root.join("State");
        fs::create_dir_all(&primary).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(primary.join("source.txt"), "new content").unwrap();
        fs::write(worktree.join("destination.txt"), "user content").unwrap();
        let rule = FileRule {
            from: "source.txt".into(),
            to: "destination.txt".into(),
            ..Default::default()
        };
        let git = crate::git::GitRunner::new("git.exe", &worktree);
        let mut record = PreparationRecord {
            run_id: "rollback-run".into(),
            ..Default::default()
        };
        let mut claimed = BTreeMap::new();
        let mut context = PlacementContext {
            worktree: &worktree,
            primary: &primary,
            dependencies: None,
            dependencies_repository: Path::new(""),
            git: &git,
            approval: None,
            record: &mut record,
            state_root: &state,
            claimed: &mut claimed,
            hardlink: |s, d| fs::hard_link(s, d),
        };
        assert!(context.apply(&rule).is_err());
        let token = context.record.conflict.take().unwrap().token;
        context.approval = Some(&token);
        context.claimed.clear();
        let temporary = worktree.join(format!(
            ".ParallelDev-rollback-run-{}.tmp",
            &hash(b"destination.txt")[..12]
        ));
        fs::write(&temporary, "existing temporary file").unwrap();
        assert!(context.apply(&rule).is_err());
        assert_eq!(
            fs::read_to_string(worktree.join("destination.txt")).unwrap(),
            "user content"
        );
        assert_eq!(
            fs::read_to_string(primary.join("source.txt")).unwrap(),
            "new content"
        );
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
            .open(worktree.join("destination.txt"))
            .unwrap();
        assert!(context.apply(&rule).is_err());
        assert_eq!(
            fs::read_to_string(worktree.join("destination.txt")).unwrap(),
            "user content"
        );
        drop(held);
        fs::create_dir(primary.join("empty")).unwrap();
        fs::create_dir(worktree.join("existing")).unwrap();
        fs::write(worktree.join("existing/keep.txt"), "keep").unwrap();
        context
            .apply(&FileRule {
                from: "empty".into(),
                to: "existing".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            fs::read_to_string(worktree.join("existing/keep.txt")).unwrap(),
            "keep"
        );
        // An unavailable hardlink operation falls back to an independent copy.
        fs::write(worktree.join("library.dll"), "runtime").unwrap();
        context.hardlink = |_, _| Err(io::Error::other("simulated filesystem hardlink failure"));
        let rule = FileRule {
            source: Source::Environment,
            from: "library.dll".into(),
            to: "Bin/library.dll".into(),
            mode: Placement::Hardlink,
            ..Default::default()
        };
        let warnings = context.apply(&rule).unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            context.record.files["bin\\library.dll"].mode,
            Placement::Copy
        );
        fs::write(worktree.join("Bin/library.dll"), "changed copy").unwrap();
        assert_eq!(
            fs::read_to_string(worktree.join("library.dll")).unwrap(),
            "runtime"
        );
    }
}
