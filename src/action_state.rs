use crate::model::{CommandAction, CommandActionKind};
use crate::win::wide;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum ActionRunStatus {
    Running,
    Succeeded,
    Failed,
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ActionRunResult {
    pub run_id: u64,
    pub action_name: String,
    pub kind: CommandActionKind,
    pub status: ActionRunStatus,
    pub started_at_ms: u64,
    pub duration_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub log_path: PathBuf,
}

impl Default for ActionRunResult {
    fn default() -> Self {
        Self {
            run_id: 0,
            action_name: String::new(),
            kind: CommandActionKind::Script,
            status: ActionRunStatus::Unknown,
            started_at_ms: 0,
            duration_ms: None,
            exit_code: None,
            log_path: PathBuf::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ActionStateStore {
    pub worktrees: HashMap<String, HashMap<String, ActionRunResult>>,
}

impl ActionStateStore {
    pub fn load(path: &Path) -> io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let mut store: Self = serde_json::from_slice(&fs::read(path)?)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        for actions in store.worktrees.values_mut() {
            for result in actions.values_mut() {
                if result.status == ActionRunStatus::Running {
                    result.status = ActionRunStatus::Unknown;
                }
            }
        }
        Ok(store)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("action-state path has no parent directory"))?;
        fs::create_dir_all(parent)?;
        let temporary = path.with_extension("json.tmp");
        fs::write(
            &temporary,
            serde_json::to_vec_pretty(self).map_err(io::Error::other)?,
        )?;
        let temporary = wide(temporary);
        let destination = wide(path);
        // SAFETY: paths are nul-terminated and remain valid through the atomic replacement.
        if unsafe {
            MoveFileExW(
                temporary.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            let _ = fs::remove_file(path.with_extension("json.tmp"));
            return Err(error);
        }
        Ok(())
    }

    pub fn record_running(
        &mut self,
        worktree: &str,
        action: &CommandAction,
        run_id: u64,
        started_at_ms: u64,
        log_path: PathBuf,
    ) {
        self.worktrees
            .entry(worktree.to_owned())
            .or_default()
            .insert(
                action.id.clone(),
                ActionRunResult {
                    run_id,
                    action_name: action.name.clone(),
                    kind: action.kind,
                    status: ActionRunStatus::Running,
                    started_at_ms,
                    duration_ms: None,
                    exit_code: None,
                    log_path,
                },
            );
    }

    pub fn record_finished(
        &mut self,
        worktree: &str,
        action_id: &str,
        run_id: u64,
        exit_code: i32,
        duration_ms: u64,
    ) -> bool {
        let Some(result) = self
            .worktrees
            .get_mut(worktree)
            .and_then(|actions| actions.get_mut(action_id))
        else {
            return false;
        };
        if result.run_id != run_id {
            return false;
        }
        result.status = if exit_code == 0 {
            ActionRunStatus::Succeeded
        } else {
            ActionRunStatus::Failed
        };
        result.exit_code = Some(exit_code);
        result.duration_ms = Some(duration_ms);
        true
    }

    pub fn prune(&mut self, worktrees: &[String]) -> bool {
        let keep: HashSet<&str> = worktrees.iter().map(String::as_str).collect();
        let before = self.worktrees.len();
        self.worktrees.retain(|key, _| keep.contains(key.as_str()));
        before != self.worktrees.len()
    }

    pub fn actions_for(&self, worktree: &str) -> Option<&HashMap<String, ActionRunResult>> {
        self.worktrees.get(worktree)
    }

    pub fn latest_build<'a>(
        &'a self,
        worktree: &str,
        actions: &[CommandAction],
    ) -> Option<&'a ActionRunResult> {
        let results = self.worktrees.get(worktree)?;
        actions
            .iter()
            .filter(|action| action.kind == CommandActionKind::Build)
            .filter_map(|action| results.get(&action.id))
            .max_by_key(|result| result.started_at_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempFile(PathBuf);

    impl TempFile {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "ParallelDev-Action-State-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root.join("action-state.json"))
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            if let Some(parent) = self.0.parent() {
                let _ = fs::remove_dir_all(parent);
            }
        }
    }

    #[test]
    fn running_action_is_unknown_after_reload_and_completed_result_persists() {
        let file = TempFile::new();
        let mut store = ActionStateStore::default();
        let action = CommandAction {
            id: "client-build".to_owned(),
            name: "Client Build".to_owned(),
            kind: CommandActionKind::Build,
            ..CommandAction::default()
        };
        store.record_running(
            r"d:\work\fix-client",
            &action,
            21,
            1000,
            PathBuf::from(r"d:\ParallelDev\Build-client.log"),
        );
        store.save(&file.0).unwrap();
        assert_eq!(
            ActionStateStore::load(&file.0)
                .unwrap()
                .actions_for(r"d:\work\fix-client")
                .unwrap()["client-build"]
                .status,
            ActionRunStatus::Unknown
        );

        assert!(store.record_finished(r"d:\work\fix-client", "client-build", 21, 0, 2500));
        store.save(&file.0).unwrap();
        let restored = ActionStateStore::load(&file.0).unwrap();
        let result = &restored.actions_for(r"d:\work\fix-client").unwrap()["client-build"];
        assert_eq!(result.status, ActionRunStatus::Succeeded);
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.duration_ms, Some(2500));
    }

    #[test]
    fn stale_completion_does_not_overwrite_newer_run() {
        let mut store = ActionStateStore::default();
        let action = CommandAction::default();
        store.record_running("wt", &action, 2, 200, PathBuf::new());

        assert!(!store.record_finished("wt", &action.id, 1, 1, 100));
        assert_eq!(
            store.actions_for("wt").unwrap()[&action.id].status,
            ActionRunStatus::Running
        );
    }

    #[test]
    fn same_action_is_tracked_independently_for_each_worktree() {
        let mut store = ActionStateStore::default();
        let action = CommandAction::default();
        store.record_running("worktree-a", &action, 1, 100, PathBuf::from("a.log"));
        store.record_running("worktree-b", &action, 2, 200, PathBuf::from("b.log"));

        assert!(store.record_finished("worktree-a", &action.id, 1, 7, 450));
        let failed = &store.actions_for("worktree-a").unwrap()[&action.id];
        assert_eq!(failed.exit_code, Some(7));
        assert_eq!(failed.duration_ms, Some(450));
        assert_eq!(failed.status, ActionRunStatus::Failed);
        let other = &store.actions_for("worktree-b").unwrap()[&action.id];
        assert_eq!(other.status, ActionRunStatus::Running);
        assert_eq!(other.log_path, PathBuf::from("b.log"));
    }
}
