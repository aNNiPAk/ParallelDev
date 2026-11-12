use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(dead_code)]
pub enum EnvironmentStatus {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DevelopmentEnvironment {
    pub branch_name: String,
    pub worktree_path: PathBuf,
    pub is_primary_worktree: bool,
    pub status: EnvironmentStatus,
    pub virtual_drive_letter: char,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ApplicationProfile {
    pub name: String,
    pub executable_path: PathBuf,
    pub arguments: String,
    pub working_directory: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct BuildProfile {
    pub command: String,
    pub arguments: String,
    pub working_directory: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum CommandActionKind {
    Build,
    #[default]
    Script,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct CommandAction {
    pub id: String,
    pub name: String,
    pub kind: CommandActionKind,
    pub command: String,
    pub arguments: String,
    pub working_directory: String,
    pub pinned: bool,
    pub npm_script: Option<String>,
}

impl Default for CommandAction {
    fn default() -> Self {
        Self {
            id: "build-default".to_owned(),
            name: "Build".to_owned(),
            kind: CommandActionKind::Build,
            command: String::new(),
            arguments: String::new(),
            working_directory: String::new(),
            pinned: true,
            npm_script: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct AppSettings {
    pub preparation: Option<crate::preparation::PreparationProfile>,
    pub repository_path: PathBuf,
    pub worktrees_root: PathBuf,
    pub virtual_drive_letter: char,
    pub default_base_branch: String,
    pub git_executable: PathBuf,
    pub shared_directories: Vec<String>,
    pub shared_files: Vec<String>,
    pub applications: Vec<ApplicationProfile>,
    pub vs_code_client_directory: String,
    pub vs_code_server_directory: String,
    pub initialize_submodules: bool,
    pub build: BuildProfile,
    pub actions: Vec<CommandAction>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            preparation: None,
            repository_path: PathBuf::new(),
            worktrees_root: PathBuf::new(),
            virtual_drive_letter: 'R',
            default_base_branch: "master".to_owned(),
            git_executable: PathBuf::from("git.exe"),
            shared_directories: vec!["node_modules".to_owned()],
            shared_files: Vec::new(),
            applications: Vec::new(),
            vs_code_client_directory: "Client".into(),
            vs_code_server_directory: "Server".into(),
            initialize_submodules: true,
            build: BuildProfile::default(),
            actions: vec![CommandAction::default()],
        }
    }
}

impl AppSettings {
    pub fn application(&self, name: &str) -> Option<&ApplicationProfile> {
        self.applications
            .iter()
            .find(|profile| profile.name.eq_ignore_ascii_case(name))
    }

    pub fn set_application(&mut self, profile: ApplicationProfile) {
        if let Some(existing) = self
            .applications
            .iter_mut()
            .find(|item| item.name.eq_ignore_ascii_case(&profile.name))
        {
            *existing = profile;
        } else {
            self.applications.push(profile);
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitBranch {
    pub name: String,
    pub reference_name: String,
    pub is_current: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GitWorktree {
    pub path: PathBuf,
    pub head: String,
    pub branch_reference: Option<String>,
    pub is_bare: bool,
    pub is_detached: bool,
    pub is_locked: bool,
    pub lock_reason: Option<String>,
    pub prunable_reason: Option<String>,
}

impl GitWorktree {
    pub fn branch_name(&self) -> Option<&str> {
        self.branch_reference
            .as_deref()
            .and_then(|value| value.strip_prefix("refs/heads/"))
    }
}
