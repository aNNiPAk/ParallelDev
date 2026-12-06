pub mod cache_cli;
mod files;
mod gitlab;
mod metadata;
mod runner;

pub use runner::{PreparationEvent, PreparationRequest, busy, fetch, inspect, run};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::windows::fs::OpenOptionsExt;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub type PrepResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Primary,
    Dependencies,
    Environment,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Placement {
    #[default]
    Copy,
    Hardlink,
    Junction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct FileRule {
    pub name: String,
    pub source: Source,
    pub from: String,
    pub to: String,
    pub mode: Placement,
    pub patterns: Vec<String>,
    pub enabled: bool,
    pub required: bool,
}
impl Default for FileRule {
    fn default() -> Self {
        Self {
            name: "New rule".into(),
            source: Source::Primary,
            from: String::new(),
            to: String::new(),
            mode: Placement::Copy,
            patterns: Vec::new(),
            enabled: true,
            required: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct PreparationCommand {
    pub generates_metadata: bool,
    pub name: String,
    pub command: String,
    pub arguments: String,
    pub working_directory: String,
    pub enabled: bool,
    pub required: bool,
}
impl Default for PreparationCommand {
    fn default() -> Self {
        Self {
            name: "New command".into(),
            generates_metadata: false,
            command: String::new(),
            arguments: String::new(),
            working_directory: String::new(),
            enabled: false,
            required: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct PreparationProfile {
    pub metadata_zip: String,
    pub enabled: bool,
    pub dependencies_repository: PathBuf,
    pub version_file: String,
    pub rules: Vec<FileRule>,
    pub commands: Vec<PreparationCommand>,
}
impl Default for PreparationProfile {
    fn default() -> Self {
        Self {
            enabled: false,
            dependencies_repository: PathBuf::new(),
            metadata_zip: String::new(),
            version_file: "Build/deps.ver".into(),
            rules: Vec::new(),
            commands: Vec::new(),
        }
    }
}
impl PreparationProfile {
    pub fn template_for(company_dev: bool) -> Self {
        let mut profile = Self::default();
        for (from, to) in [
            ("win/libs/Libs-x64", "Server/Bin"),
            ("win/libs/Libs-db-x64", "Server/Bin"),
            ("win/libs/librdkafka-x64", "Server/Bin"),
            ("linux/libs", "Server/Bin"),
            ("linux/desktop/libtcmalloc", "Embedded/Bin"),
        ] {
            profile.rules.push(FileRule {
                name: format!("Copy {from}"),
                source: Source::Dependencies,
                from: from.into(),
                to: to.into(),
                ..Default::default()
            });
        }
        let targets: &[&str] = if company_dev {
            &[
                "Embedded/Bin",
                "Company/Server/Bin",
                "Company/Bin",
                "Share/Libraries/rpc/Gen/RpcCodeGen",
            ]
        } else {
            &["Embedded/Bin", "App/Server/Bin", "App/Bin"]
        };
        for &to in targets {
            profile.rules.push(FileRule {
                name: format!("Runtime → {to}"),
                source: Source::Environment,
                from: "Server/Bin".into(),
                to: to.into(),
                mode: Placement::Hardlink,
                patterns: vec!["*.dll".into(), "*.so".into(), "*.so.*".into()],
                ..Default::default()
            });
        }
        for path in [
            "AGENTS.md",
            "MEMORY.md",
            "Client/MEMORY.md",
            "Docs/How to add new Viewer.md",
        ]
        .into_iter()
        .filter(|_| !company_dev)
        {
            profile.rules.push(FileRule {
                name: format!("Copy {path}"),
                from: path.into(),
                to: path.into(),
                required: false,
                ..Default::default()
            });
        }
        for path in ["Share/Libraries/packages", "Embedded/Bin/cef"] {
            profile.rules.push(FileRule {
                name: format!("Shared {path}"),
                from: path.into(),
                to: path.into(),
                mode: Placement::Junction,
                enabled: false,
                ..Default::default()
            });
        }
        for (name, args, cwd) in [
            (
                "pas2xml code generation",
                "./pas2xml.sh",
                "Share/Libraries/rpc/Gen/pas2xml",
            ),
            (
                "RPC code generation",
                "./RpcCodeGen.sh",
                "Share/Libraries/rpc/Gen/RpcCodeGen",
            ),
            (
                "npm install RPC generator",
                "install",
                "Share/Libraries/rpc/Gen/RpcGenRunner",
            ),
            ("npm install Client", "install", "Client"),
        ] {
            profile.commands.push(PreparationCommand {
                name: name.into(),
                arguments: args.into(),
                working_directory: cwd.into(),
                ..Default::default()
            });
        }
        profile
    }
    pub fn validate(&self, shared: impl Iterator<Item = String>) -> PrepResult<()> {
        relative(&self.version_file)?;
        if self.enabled
            && self.dependencies_repository.as_os_str().is_empty()
            && self
                .rules
                .iter()
                .any(|r| r.enabled && r.source == Source::Dependencies)
        {
            return Err("Select the dependencies repository before enabling this profile".into());
        }
        let shared = shared.collect::<Vec<_>>();
        if !self.metadata_zip.is_empty() {
            if !matches!(self.metadata_zip.as_str(), "local" | "gitlab")
                && !self.metadata_zip.contains("{commit}")
            {
                return Err("Metadata ZIP location must contain {commit}".into());
            }
            if metadata::ROOTS
                .iter()
                .any(|root| shared.iter().any(|p| overlap(root, p)))
            {
                return Err("Metadata output overlaps an existing shared path".into());
            }
        }
        for rule in self.rules.iter().filter(|r| r.enabled) {
            relative(&rule.from)?;
            relative(&rule.to)?;
            if rule.source == Source::Dependencies && rule.mode != Placement::Copy {
                return Err(
                    "Dependencies must be copied before linking inside an environment".into(),
                );
            }
            if rule.mode == Placement::Hardlink && rule.source != Source::Environment {
                return Err("Hardlinks are only supported within one environment".into());
            }
            if rule.mode == Placement::Junction
                && (rule.source != Source::Primary || !rule.patterns.is_empty())
            {
                return Err(
                    "Junctions require a directory in the primary checkout and no patterns".into(),
                );
            }
            if rule
                .patterns
                .iter()
                .any(|p| !matches!(p.as_str(), "*.dll" | "*.so" | "*.so.*"))
            {
                return Err("Supported masks: *.dll, *.so, *.so.*".into());
            }
            if shared.iter().any(|p| overlap(p, &rule.to)) {
                return Err(format!(
                    "Preparation destination {} overlaps an existing shared path",
                    rule.to
                )
                .into());
            }
        }
        for command in self.commands.iter().filter(|c| c.enabled) {
            if command.command.trim().is_empty() {
                return Err(format!("Set executable for {}", command.name).into());
            }
            if !command.working_directory.is_empty() {
                relative(&command.working_directory)?;
            }
        }
        Ok(())
    }
}

pub fn relative(value: &str) -> PrepResult<PathBuf> {
    // Reject Windows aliases, ADS, device names and trailing-dot normalization.
    let value = value.replace('\\', "/");
    if value.is_empty() || value.starts_with('/') {
        return Err("A non-empty relative path is required".into());
    }
    let mut result = PathBuf::new();
    for part in value.split('/') {
        if part == "." {
            continue;
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if part.is_empty()
            || part == ".."
            || part.eq_ignore_ascii_case(".git")
            || part.ends_with([' ', '.'])
            || part
                .chars()
                .any(|c| c.is_control() || "<>:\"|?*".contains(c))
            || matches!(
                stem.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
        {
            return Err(format!("Unsafe relative path: {value}").into());
        }
        result.push(part);
    }
    if result.as_os_str().is_empty() {
        return Err("Repository root is not a file destination".into());
    }
    Ok(result)
}
pub fn key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches("\\\\?\\")
        .trim_end_matches('\\')
        .to_lowercase()
}
pub fn overlap(a: &str, b: &str) -> bool {
    let a = key(Path::new(a));
    let b = key(Path::new(b));
    a == b || a.starts_with(&format!("{b}\\")) || b.starts_with(&format!("{a}\\"))
}
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn id(path: &Path) -> String {
    hash(key(&path.canonicalize().unwrap_or_else(|_| path.to_path_buf())).as_bytes())
}
pub fn profile_hash(profile: &PreparationProfile) -> String {
    hash(&serde_json::to_vec(profile).expect("serializable profile"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreparationStatus {
    #[default]
    NotPrepared,
    Preparing,
    NeedsConfirmation,
    Ready,
    ReadyWithWarnings,
    Failed,
    Unknown,
}
impl PreparationStatus {
    pub fn ready(self) -> bool {
        matches!(self, Self::Ready | Self::ReadyWithWarnings)
    }
    pub fn busy(self) -> bool {
        self == Self::Preparing
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StepResult {
    pub name: String,
    pub status: String,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub log: PathBuf,
    pub message: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ManagedFile {
    pub fingerprint: String,
    pub mode: Placement,
    pub source: PathBuf,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Conflict {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub token: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PreparationRecord {
    pub profile: Option<PreparationProfile>,
    pub run_id: String,
    pub status: PreparationStatus,
    pub head: String,
    pub profile_hash: String,
    pub required_version: String,
    pub prepared_version: String,
    pub dependencies_commit: String,
    pub steps: Vec<StepResult>,
    pub files: BTreeMap<String, ManagedFile>,
    pub backups: Vec<PathBuf>,
    pub conflict: Option<Conflict>,
    pub message: String,
    pub log: PathBuf,
}
impl PreparationRecord {
    pub fn load(root: &Path, path: &Path) -> PrepResult<Self> {
        let file = root.join(format!("{}.json", id(path)));
        if !file.exists() {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&fs::read(file)?)?)
    }
    pub fn save(&self, root: &Path, path: &Path) -> PrepResult<()> {
        fs::create_dir_all(root)?;
        let file = root.join(format!("{}.json", id(path)));
        let temporary = file.with_extension(format!("{}.tmp", self.run_id));
        fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        let from = crate::win::wide(&temporary);
        let to = crate::win::wide(&file);
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                    | windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

// The file remains on disk; its exclusive Windows handle, not its existence,
// owns the lock. A crash releases it without stale-lock heuristics.
pub struct ExclusiveLock {
    _file: fs::File,
}
impl ExclusiveLock {
    pub fn acquire(root: &Path, path: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        Ok(Self {
            _file: fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .share_mode(0)
                .open(root.join(format!("{}.lock", id(path))))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preparation_settings_and_template_are_opt_in() {
        let settings: crate::model::AppSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.preparation.is_none());
        let company = PreparationProfile::template_for(true);
        company.validate(std::iter::empty()).unwrap();
        assert_eq!(company.rules.len(), 11);
        assert!(company.rules.iter().any(|r| r.enabled
            && r.mode == Placement::Hardlink
            && r.to == "Share/Libraries/rpc/Gen/RpcCodeGen"));
        let profile = PreparationProfile::template_for(false);
        assert_eq!(profile.rules.len(), 14);
        assert_eq!(profile.commands.len(), 4);
        assert!(
            profile
                .commands
                .iter()
                .all(|c| !c.enabled && c.required && c.command.is_empty())
        );
        assert!(
            profile
                .rules
                .iter()
                .filter(|r| r.mode == Placement::Junction)
                .all(|r| !r.enabled)
        );
        profile.validate(std::iter::empty()).unwrap();
        let mut settings = settings;
        settings.preparation = Some(profile.clone());
        let restored: crate::model::AppSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored.preparation, Some(profile));
    }
    #[test]
    fn rejects_unsafe_paths_and_shared_overlap() {
        for path in [
            "../x",
            "R:/x",
            "a/.git/config",
            "a/b:stream",
            "a/NUL.txt",
            "a./x",
            "/x",
        ] {
            assert!(relative(path).is_err(), "{path}");
        }
        let profile = PreparationProfile::template_for(false);
        assert!(profile.validate(std::iter::once("Server".into())).is_err());
    }
}
