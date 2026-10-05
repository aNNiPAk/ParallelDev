use crate::git::{GitError, GitRunner};
use crate::model::GitWorktree;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub fn parse_worktree_porcelain(output: &str) -> Result<Vec<GitWorktree>, String> {
    let mut result = Vec::new();
    let mut current: Option<GitWorktree> = None;
    for line in output.lines().chain(std::iter::once("")) {
        if line.is_empty() {
            if let Some(record) = current.take() {
                if record.path.as_os_str().is_empty() {
                    return Err("worktree record is missing its path".to_owned());
                }
                result.push(record);
            }
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            if let Some(record) = current.take() {
                result.push(record);
            }
            current = Some(GitWorktree {
                path: PathBuf::from(value),
                ..GitWorktree::default()
            });
            continue;
        }
        let record = current
            .as_mut()
            .ok_or_else(|| format!("unexpected field before worktree: {key}"))?;
        match key {
            "HEAD" => record.head = value.to_owned(),
            "branch" => record.branch_reference = Some(value.to_owned()),
            "bare" => record.is_bare = true,
            "detached" => record.is_detached = true,
            "locked" => {
                record.is_locked = true;
                record.lock_reason = (!value.is_empty()).then(|| value.to_owned());
            }
            "prunable" => record.prunable_reason = (!value.is_empty()).then(|| value.to_owned()),
            _ => {}
        }
    }
    Ok(result)
}

pub fn default_worktree_path(root: &Path, branch: &str) -> Result<PathBuf, String> {
    if branch.trim().is_empty() {
        return Err("branch name is required".to_owned());
    }
    let invalid: HashSet<char> = ['<', '>', ':', '"', '/', '\\', '|', '?', '*']
        .into_iter()
        .collect();
    let mut name: String = branch
        .chars()
        .map(|character| {
            if invalid.contains(&character) {
                '-'
            } else {
                character
            }
        })
        .collect();
    name = name.trim_matches([' ', '.', '-']).to_owned();
    while name.contains("--") {
        name = name.replace("--", "-");
    }
    if name.is_empty() {
        name = "worktree".to_owned();
    }
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved
        .iter()
        .any(|value| value.eq_ignore_ascii_case(&name))
    {
        name.insert(0, '_');
    }
    Ok(root.join(name))
}

pub struct WorktreeService {
    git: GitRunner,
}

impl WorktreeService {
    pub fn new(git: GitRunner) -> Self {
        Self { git }
    }

    pub fn create_new(
        &self,
        branch: &str,
        base: &str,
        path: &Path,
    ) -> Result<GitWorktree, GitError> {
        let path_text = path.to_string_lossy().into_owned();
        self.git
            .run(None, ["worktree", "add", "-b", branch, &path_text, base])?;
        self.find(path)
    }

    pub fn create_existing(&self, branch: &str, path: &Path) -> Result<GitWorktree, GitError> {
        let path_text = path.to_string_lossy().into_owned();
        self.git
            .run(None, ["worktree", "add", &path_text, branch])?;
        self.find(path)
    }

    pub fn remove(&self, path: &Path) -> Result<(), GitError> {
        let worktrees = self.git.worktrees()?;
        if worktrees
            .first()
            .is_some_and(|item| paths_equal(&item.path, path))
        {
            return Err(GitError {
                command: "git worktree remove".to_owned(),
                exit_code: None,
                stdout: String::new(),
                stderr: "the primary worktree cannot be removed".to_owned(),
            });
        }
        let path_text = path.to_string_lossy().into_owned();
        self.git.run(None, ["worktree", "remove", &path_text])?;
        Ok(())
    }

    fn find(&self, path: &Path) -> Result<GitWorktree, GitError> {
        self.git
            .worktrees()?
            .into_iter()
            .find(|item| paths_equal(&item.path, path))
            .ok_or_else(|| GitError {
                command: "git worktree list --porcelain".to_owned(),
                exit_code: None,
                stdout: String::new(),
                stderr: format!("new worktree was not reported: {}", path.display()),
            })
    }
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(path)
        };
        absolute
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    normalize(left) == normalize(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_records() {
        let parsed = parse_worktree_porcelain(
            "worktree D:/Работа/Product\nHEAD abc\nbranch refs/heads/main\n\nworktree D:/Work/fix\nHEAD def\ndetached\nlocked maintenance\nprunable missing\n\n",
        )
        .unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].branch_name(), Some("main"));
        assert!(parsed[1].is_detached);
        assert_eq!(parsed[1].lock_reason.as_deref(), Some("maintenance"));
        assert_eq!(parsed[1].prunable_reason.as_deref(), Some("missing"));
    }

    #[test]
    fn normalizes_branch_for_directory() {
        let path = default_worktree_path(
            Path::new(r"D:\Work\Product.worktrees"),
            "feature/llm:settings",
        )
        .unwrap();
        assert!(path.ends_with("feature-llm-settings"));
    }

    #[test]
    fn matches_windows_paths_from_git_and_relative_user_input() {
        assert!(paths_equal(
            Path::new(r"D:\Work\Fix"),
            Path::new("d:/work/fix/")
        ));
        let relative = Path::new("scenario-worktree");
        assert!(paths_equal(
            relative,
            &std::env::current_dir().unwrap().join(relative)
        ));
    }
}
