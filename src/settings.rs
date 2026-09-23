use crate::model::AppSettings;
use std::error::Error;
use std::fs;
use std::io;
use std::path::Component;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

use crate::win::wide;

pub type SettingsResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub fn default_path() -> SettingsResult<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not defined")?;
    Ok(PathBuf::from(local)
        .join("ParallelDev")
        .join("settings.json"))
}

pub fn load(path: &Path) -> SettingsResult<AppSettings> {
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let json = fs::read_to_string(path)?;
    let settings = serde_json::from_str(&json)?;
    validate(&settings)?;
    Ok(settings)
}

pub fn save(path: &Path, settings: &AppSettings) -> SettingsResult<()> {
    validate(settings)?;
    let parent = path
        .parent()
        .ok_or("settings path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(settings)?)?;
    let temporary_wide = wide(&temporary);
    let path_wide = wide(path);
    // SAFETY: both paths are live, nul-terminated UTF-16 buffers. MoveFileExW provides
    // atomic replacement on the same volume and flushes the completed move to disk.
    if unsafe {
        MoveFileExW(
            temporary_wide.as_ptr(),
            path_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

pub fn validate(settings: &AppSettings) -> SettingsResult<()> {
    if !settings.virtual_drive_letter.is_ascii_alphabetic() {
        return Err("virtual drive letter must be A-Z".into());
    }
    if settings.default_base_branch.trim().is_empty() {
        return Err("default base branch is required".into());
    }
    if settings.git_executable.as_os_str().is_empty() {
        return Err("Git executable is required".into());
    }
    for directory in &settings.shared_directories {
        validate_relative_shared_path(directory)?;
    }
    for file in &settings.shared_files {
        validate_relative_shared_path(file)?;
    }
    if settings.shared_directories.iter().any(|directory| {
        settings.shared_files.iter().any(|file| {
            file.eq_ignore_ascii_case(directory)
                || file.starts_with(&format!("{directory}\\"))
                || directory.starts_with(&format!("{file}\\"))
        })
    }) {
        return Err("shared files and directories cannot overlap".into());
    }
    if !settings.repository_path.as_os_str().is_empty()
        && !settings.worktrees_root.as_os_str().is_empty()
        && is_inside(&settings.repository_path, &settings.worktrees_root)?
    {
        return Err("worktrees root cannot be inside the primary repository".into());
    }
    Ok(())
}

fn validate_relative_shared_path(value: &str) -> SettingsResult<()> {
    let directory = value.trim();
    let path = Path::new(directory);
    if directory.is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_)
                    | Component::RootDir
                    | Component::ParentDir
                    | Component::CurDir
            )
        })
    {
        return Err(format!(
            "shared path must be a relative path inside the repository: {directory}"
        )
        .into());
    }
    Ok(())
}

fn is_inside(parent: &Path, candidate: &Path) -> SettingsResult<bool> {
    let parent = absolute(parent)?;
    let candidate = absolute(candidate)?;
    Ok(candidate == parent || candidate.starts_with(&parent))
}

fn absolute(path: &Path) -> SettingsResult<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let root =
            std::env::temp_dir().join(format!("ParallelDev-Rust-Settings-{}", std::process::id()));
        let path = root.join("settings.json");
        let expected = AppSettings {
            repository_path: PathBuf::from(r"D:\Work\Product"),
            worktrees_root: PathBuf::from(r"D:\Work\Product.worktrees"),
            default_base_branch: "main".to_owned(),
            ..AppSettings::default()
        };
        save(&path, &expected).unwrap();
        assert_eq!(load(&path).unwrap(), expected);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_directories_must_stay_relative() {
        let mut settings = AppSettings {
            shared_directories: vec![r"..\outside".to_owned()],
            ..AppSettings::default()
        };
        assert!(validate(&settings).is_err());

        settings.shared_directories = vec![r"ThirdParty\Runtime".to_owned()];
        assert!(validate(&settings).is_ok());
    }

    #[test]
    fn shared_files_must_be_relative_and_must_not_overlap_directories() {
        let mut settings = AppSettings {
            shared_files: vec![r"Bin\runtime.dll".to_owned()],
            ..AppSettings::default()
        };
        assert!(validate(&settings).is_ok());

        settings.shared_files = vec![r"..\outside.dll".to_owned()];
        assert!(validate(&settings).is_err());

        settings.shared_files = vec![r"ThirdParty\Runtime\runtime.dll".to_owned()];
        settings.shared_directories = vec![r"ThirdParty\Runtime".to_owned()];
        assert!(validate(&settings).is_err());
    }

    #[test]
    fn older_settings_without_shared_files_use_empty_list() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();

        assert!(settings.shared_files.is_empty());
        assert_eq!(settings.shared_directories, ["node_modules"]);
    }
}
