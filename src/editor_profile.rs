//! Seed isolated VS Code instances with portable user preferences, never shared
//! databases, running-instance locks, workspace history or authentication state.
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub fn seed(source: &Path, destination: &Path) -> io::Result<()> {
    ordinary(source)?;
    ordinary(destination)?;
    for name in [
        "settings.json",
        "keybindings.json",
        "tasks.json",
        "chatLanguageModels.json",
    ] {
        copy_missing(&source.join(name), &destination.join(name))?;
    }
    copy_directory(&source.join("snippets"), &destination.join("snippets"))?;
    Ok(())
}

fn ordinary(path: &Path) -> io::Result<Option<fs::Metadata>> {
    use std::os::windows::fs::MetadataExt;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(io::Error::other(format!(
                    "VS Code profile path is a reparse point: {}",
                    path.display()
                )));
            }
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn copy_missing(source: &Path, destination: &Path) -> io::Result<()> {
    if ordinary(destination)?.is_some() || ordinary(source)?.is_none() {
        return Ok(());
    }
    let content = fs::read(source)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
    {
        Ok(mut output) => {
            if let Err(error) = output.write_all(&content) {
                drop(output);
                let _ = fs::remove_file(destination);
                return Err(error);
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

fn copy_directory(source: &Path, destination: &Path) -> io::Result<()> {
    if ordinary(source)?.is_none() {
        return Ok(());
    }
    ordinary(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        if ordinary(&path)?.is_some_and(|metadata| metadata.is_dir()) {
            copy_directory(&path, &target)?;
        } else {
            copy_missing(&path, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeds_models_and_jsonc_without_overwriting_local_preferences() {
        let root = std::env::temp_dir().join(format!(
            "ParallelDev editor seed {}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source = root.join("source");
        let destination = root.join("destination");
        fs::create_dir_all(source.join("snippets")).unwrap();
        fs::write(source.join("settings.json"), "{ // JSONC\n}").unwrap();
        fs::write(
            source.join("chatLanguageModels.json"),
            "[{\"url\":\"http://localhost:1234\"}]",
        )
        .unwrap();
        fs::write(source.join("snippets/test.json"), "{}").unwrap();
        fs::write(source.join("state.vscdb"), "do not copy").unwrap();
        seed(&source, &destination).unwrap();
        assert_eq!(
            fs::read(source.join("chatLanguageModels.json")).unwrap(),
            fs::read(destination.join("chatLanguageModels.json")).unwrap()
        );
        assert!(!destination.join("state.vscdb").exists());
        fs::write(destination.join("settings.json"), "local preferences").unwrap();
        seed(&source, &destination).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join("settings.json")).unwrap(),
            "local preferences"
        );
        assert!(destination.join("snippets/test.json").is_file());
    }
}
