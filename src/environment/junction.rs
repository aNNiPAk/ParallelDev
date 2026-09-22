use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
    let mut created = Vec::new();
    for relative in directories {
        let source = primary_worktree.join(relative).canonicalize()?;
        let destination = target_worktree.join(relative);
        let result = (|| -> io::Result<bool> {
            if fs::symlink_metadata(&destination).is_ok() {
                if junction::exists(&destination)? {
                    return Ok(false);
                }
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", destination.display()),
                ));
            }
            if let Some(parent) = destination.parent()
                && !parent.is_dir()
            {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("parent directory {} does not exist", parent.display()),
                ));
            }
            junction::create(&source, &destination)?;
            Ok(true)
        })();
        let created_here = match result {
            Ok(created_here) => created_here,
            Err(error) => {
                for path in created.iter().rev() {
                    let _ = junction::delete(path);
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
        if junction::exists(&path)? {
            junction::delete(&path)?;
            if path.is_dir() {
                fs::remove_dir(&path)?;
            }
            removed.push(path);
        }
    }
    Ok(removed)
}

pub fn has_shared_directory_junctions(worktree: &Path, directories: &[String]) -> bool {
    directories
        .iter()
        .any(|relative| junction::exists(worktree.join(relative)).unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_removes_shared_junctions_without_touching_target() {
        let root =
            std::env::temp_dir().join(format!("ParallelDev-Junction-Test-{}", std::process::id()));
        let primary = root.join("primary");
        let worktree = root.join("worktree");
        let relative = vec!["node_modules".to_owned()];
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(primary.join("node_modules")).unwrap();
        fs::create_dir_all(&worktree).unwrap();

        let created = create_shared_directory_junctions(&primary, &worktree, &relative).unwrap();
        assert_eq!(created.len(), 1);
        assert!(has_shared_directory_junctions(&worktree, &relative));
        assert!(worktree.join("node_modules").is_dir());

        let removed = remove_shared_directory_junctions(&worktree, &relative).unwrap();
        assert_eq!(removed.len(), 1);
        assert!(!worktree.join("node_modules").exists());
        assert!(primary.join("node_modules").is_dir());
        fs::remove_dir_all(root).unwrap();
    }
}
