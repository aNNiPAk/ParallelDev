use crate::model::{AppSettings, CommandAction, CommandActionKind};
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
    let document: serde_json::Value = serde_json::from_str(&json)?;
    let has_actions = document.get("Actions").is_some();
    let mut settings: AppSettings = serde_json::from_value(document)?;
    if !has_actions {
        settings.actions = vec![CommandAction {
            id: "build-default".to_owned(),
            name: "Build".to_owned(),
            kind: CommandActionKind::Build,
            command: settings.build.command.clone(),
            arguments: settings.build.arguments.clone(),
            working_directory: settings.build.working_directory.clone(),
            pinned: true,
            npm_script: None,
        }];
    }
    validate(&settings)?;
    Ok(settings)
}

pub fn save(path: &Path, settings: &AppSettings) -> SettingsResult<()> {
    let mut settings = settings.clone();
    sync_legacy_build(&mut settings);
    validate(&settings)?;
    let parent = path
        .parent()
        .ok_or("settings path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(&settings)?)?;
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

fn sync_legacy_build(settings: &mut AppSettings) {
    let first_build = settings
        .actions
        .iter()
        .find(|action| action.kind == CommandActionKind::Build);
    settings.build =
        first_build.map_or_else(Default::default, |action| crate::model::BuildProfile {
            command: action.command.clone(),
            arguments: action.arguments.clone(),
            working_directory: action.working_directory.clone(),
        });
}

pub fn validate(settings: &AppSettings) -> SettingsResult<()> {
    if let Some(profile) = &settings.preparation {
        profile.validate(
            settings
                .shared_directories
                .iter()
                .chain(&settings.shared_files)
                .cloned(),
        )?;
    }
    editor_relative_directory(&settings.vs_code_client_directory)?;
    editor_relative_directory(&settings.vs_code_server_directory)?;
    if !settings.virtual_drive_letter.is_ascii_alphabetic() {
        return Err("virtual drive letter must be A-Z".into());
    }
    if settings.default_base_branch.trim().is_empty() {
        return Err("default base branch is required".into());
    }
    if settings.git_executable.as_os_str().is_empty() {
        return Err("Git executable is required".into());
    }
    let mut action_ids = std::collections::HashSet::new();
    for action in &settings.actions {
        if action.id.trim().is_empty() || !action_ids.insert(&action.id) {
            return Err("command actions must have unique, non-empty IDs".into());
        }
        if action.name.trim().is_empty() {
            return Err("command action name is required".into());
        }
        if action.npm_script.is_none()
            && action.command.trim().is_empty()
            && action.id != "build-default"
        {
            return Err(format!("command is required for action {}", action.name).into());
        }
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

pub fn editor_relative_directory(value: &str) -> SettingsResult<PathBuf> {
    let path = Path::new(value.trim());
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            _ => return Err("VS Code folder must be relative and inside the repository".into()),
        }
    }
    if relative.as_os_str().is_empty() {
        return Err("VS Code folder is required (for example Client or Server)".into());
    }
    Ok(relative)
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
    fn editor_folders_default_for_old_settings_and_round_trip() {
        let mut settings: AppSettings =
            serde_json::from_str(r#"{"RepositoryPath":"D:\\Project"}"#).unwrap();
        assert_eq!(settings.vs_code_client_directory, "Client");
        assert_eq!(settings.vs_code_server_directory, "Server");
        assert!(settings.initialize_submodules);
        settings.vs_code_client_directory = "./Frontend App".into();
        settings.vs_code_server_directory = "Backend".into();
        validate(&settings).unwrap();
        let restored: AppSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        for invalid in ["", ".", "../Server", "C:/Server", "/Server"] {
            assert!(
                editor_relative_directory(invalid).is_err(),
                "accepted {invalid}"
            );
        }
        assert_eq!(
            editor_relative_directory("./Client").unwrap(),
            PathBuf::from("Client")
        );
    }

    #[test]
    fn settings_round_trip() {
        let root =
            std::env::temp_dir().join(format!("ParallelDev-Rust-Settings-{}", std::process::id()));
        let path = root.join("settings.json");
        let expected = AppSettings {
            repository_path: PathBuf::from(r"D:\Work\Product"),
            worktrees_root: PathBuf::from(r"D:\Work\Product.worktrees"),
            default_base_branch: "main".to_owned(),
            initialize_submodules: false,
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

    #[test]
    fn legacy_build_settings_migrate_to_first_build_action() {
        let root =
            std::env::temp_dir().join(format!("ParallelDev-Legacy-Build-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        fs::write(
            &path,
            r#"{"Build":{"Command":"R:\\Build\\build.cmd","Arguments":"--fast","WorkingDirectory":"R:\\"}}"#,
        )
        .unwrap();

        let settings = load(&path).unwrap();
        assert_eq!(settings.actions.len(), 1);
        assert_eq!(settings.actions[0].kind, CommandActionKind::Build);
        assert_eq!(settings.actions[0].command, r"R:\Build\build.cmd");
        assert_eq!(settings.actions[0].arguments, "--fast");
        assert_eq!(settings.actions[0].working_directory, r"R:\");

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn multiple_actions_round_trip_without_losing_pin_order_or_npm_script() {
        let root = std::env::temp_dir().join(format!(
            "ParallelDev-Multiple-Actions-{}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        let expected = AppSettings {
            actions: vec![
                CommandAction {
                    id: "client-build".to_owned(),
                    name: "Client Build".to_owned(),
                    kind: CommandActionKind::Build,
                    command: r"R:\Build\build.cmd".to_owned(),
                    arguments: "--fast".to_owned(),
                    working_directory: r"R:\".to_owned(),
                    pinned: true,
                    npm_script: None,
                },
                CommandAction {
                    id: "client-test".to_owned(),
                    name: "test:unit".to_owned(),
                    kind: CommandActionKind::Script,
                    command: String::new(),
                    arguments: String::new(),
                    working_directory: r"R:\Client".to_owned(),
                    pinned: false,
                    npm_script: Some("test:unit".to_owned()),
                },
            ],
            ..AppSettings::default()
        };
        save(&path, &expected).unwrap();
        assert_eq!(load(&path).unwrap().actions, expected.actions);
        fs::remove_dir_all(root).unwrap();
    }
}
