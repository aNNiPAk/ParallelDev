use super::*;
use std::io::Read;
use std::os::windows::process::CommandExt;

pub const ROOTS: [&str; 2] = ["Client/pg/ts", "Server/Metadata/Pas"];

fn extract(reader: fs::File, destination: &Path) -> PrepResult<()> {
    let mut zip = zip::ZipArchive::new(reader)?;
    let mut found = [false; 2];
    let mut remaining = 1024_u64.pow(3);
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name = entry.name().replace('\\', "/");
        let Some((index, suffix)) = ROOTS.iter().enumerate().find_map(|(i, root)| {
            let (prefix, tail) = name.split_at_checked(root.len())?;
            prefix
                .eq_ignore_ascii_case(root)
                .then(|| tail.strip_prefix('/').map(|s| (i, s)))
                .flatten()
        }) else {
            continue;
        };
        if suffix.ends_with('/')
            || suffix.is_empty()
            || (index == 0 && !suffix.to_ascii_lowercase().ends_with(".d.ts"))
        {
            continue;
        }
        let path = destination.join(ROOTS[index]).join(relative(suffix)?);
        fs::create_dir_all(path.parent().ok_or("Invalid ZIP path")?)?;
        let mut file = fs::File::create_new(path)?;
        let n = io::copy(&mut entry.take(remaining + 1), &mut file)?;
        remaining = remaining.checked_sub(n).ok_or("Metadata exceeds 1 GiB")?;
        found[index] = true;
    }
    if found != [true, true] {
        return Err("ZIP must contain Client/pg/ts/*.d.ts and Server/Metadata/Pas files".into());
    }
    Ok(())
}

fn cache_dir(profile: &PreparationProfile, repo: &Path, state: &Path) -> PrepResult<PathBuf> {
    let root = state.join("MetadataCache").join(id(&repo.canonicalize()?));
    let profile_id = profile_hash(profile);
    let dir = if profile.metadata_zip == "gitlab" {
        root.join(hash(
            format!("{profile_id}:{}", gitlab::namespace(repo)?).as_bytes(),
        ))
    } else {
        root.join(profile_id)
    };
    fs::create_dir_all(&dir)?;
    Ok(dir.canonicalize()?)
}

pub fn save_generated(
    profile: &PreparationProfile,
    repo: &Path,
    state: &Path,
    tree: &Path,
    head: &str,
) -> PrepResult<()> {
    let dir = cache_dir(profile, repo, state)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    let mut writer = zip::ZipWriter::new(temp.as_file_mut());
    for (index, root) in ROOTS.iter().enumerate() {
        let mut stack = vec![files::checked(tree, root, false)?];
        let mut count = 0;
        while let Some(folder) = stack.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                if files::is_link(&path)? {
                    return Err("Metadata contains a reparse point".into());
                }
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path
                    .strip_prefix(tree)?
                    .to_str()
                    .ok_or("Invalid metadata path")?
                    .replace('\\', "/");
                if index == 0 && !name.to_ascii_lowercase().ends_with(".d.ts") {
                    continue;
                }
                writer.start_file(name, zip::write::SimpleFileOptions::default())?;
                io::copy(&mut fs::File::open(path)?, &mut writer)?;
                count += 1;
            }
        }
        if count == 0 {
            return Err(format!("Generator produced no metadata under {root}").into());
        }
    }
    writer.finish()?;
    if let Err(e) = temp.persist_noclobber(dir.join(format!("{head}.zip")))
        && e.error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.error.into());
    }
    Ok(())
}

pub fn restore(
    profile: &PreparationProfile,
    head: &str,
    repo: &Path,
    state: &Path,
    stage: &Path,
) -> PrepResult<String> {
    let dir = cache_dir(profile, repo, state)?;
    let cached = dir.join(format!("{head}.zip"));
    if cached.is_file() {
        extract(fs::File::open(cached)?, stage)?;
        return Ok(format!("Restored cached metadata for {head}"));
    }
    if profile.metadata_zip == "local" {
        return Err("No generated metadata cached for this commit".into());
    }
    let location = profile.metadata_zip.replace("{commit}", head);
    let mut download = tempfile::NamedTempFile::new_in(&dir)?;
    if location == "gitlab" {
        gitlab::download(repo, head, download.as_file_mut())?;
    } else if location.starts_with("https://") {
        let curl = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
            .join("System32/curl.exe");
        let status = std::process::Command::new(curl)
            .creation_flags(0x08000000)
            .args([
                "--disable",
                "--fail",
                "--silent",
                "--location",
                "--proto",
                "=https",
                "--max-time",
                "180",
                "--output",
            ])
            .arg(download.path())
            .arg("--")
            .arg(location)
            .status()?;
        if !status.success() {
            return Err(format!("Metadata download failed ({status})").into());
        }
    } else {
        if !Path::new(&location).is_absolute() {
            return Err("Expected absolute ZIP path or HTTPS URL".into());
        }
        io::copy(&mut fs::File::open(location)?, download.as_file_mut())?;
    }
    extract(fs::File::open(download.path())?, stage)?;
    if let Err(e) = download.persist_noclobber(cached)
        && e.error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.error.into());
    }
    Ok(format!("Imported metadata ZIP for {head}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(path: &Path, names: &[&str]) {
        let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for &name in names {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"generated").unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn restores_selected_outputs_then_reuses_zip_offline() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("a.zip");
        archive(
            &source,
            &[
                "Client\\pg\\ts\\api.d.ts",
                "Client/pg/ts/source.ts",
                "Server/Metadata/Pas/proxy.pas",
                "other.txt",
            ],
        );
        let profile = PreparationProfile {
            metadata_zip: root.path().join("{commit}.zip").display().to_string(),
            ..Default::default()
        };
        for i in 0..2 {
            let stage = tempfile::tempdir().unwrap();
            restore(&profile, "a", root.path(), root.path(), stage.path()).unwrap();
            assert!(stage.path().join("Client/pg/ts/api.d.ts").is_file());
            assert!(stage.path().join("Server/Metadata/Pas/proxy.pas").is_file());
            assert!(!stage.path().join("Client/pg/ts/source.ts").exists());
            assert!(!stage.path().join("other.txt").exists());
            if i == 0 {
                fs::remove_file(&source).unwrap();
            }
        }
    }

    #[test]
    fn generated_versions_survive_branch_round_trip() {
        let state = tempfile::tempdir().unwrap();
        let tree = tempfile::tempdir().unwrap();
        let profile = PreparationProfile {
            metadata_zip: "local".into(),
            ..Default::default()
        };
        for root in ROOTS {
            fs::create_dir_all(tree.path().join(root)).unwrap();
        }
        for revision in ["a", "b"] {
            for name in ["Client/pg/ts/api.d.ts", "Server/Metadata/Pas/proxy.pas"] {
                fs::write(tree.path().join(name), revision).unwrap();
            }
            save_generated(&profile, tree.path(), state.path(), tree.path(), revision).unwrap();
        }
        let stage = tempfile::tempdir().unwrap();
        restore(&profile, "a", tree.path(), state.path(), stage.path()).unwrap();
        assert_eq!(
            fs::read_to_string(stage.path().join("Client/pg/ts/api.d.ts")).unwrap(),
            "a"
        );
    }

    #[test]
    fn rejects_escape_and_incomplete_archive() {
        let root = tempfile::tempdir().unwrap();
        for name in ["Server/Metadata/Pas/../../outside", "other.txt"] {
            let path = root.path().join("test.zip");
            archive(&path, &["Client/pg/ts/a.d.ts", name]);
            let stage = tempfile::tempdir().unwrap();
            assert!(extract(fs::File::open(path).unwrap(), stage.path()).is_err());
        }
    }
}
