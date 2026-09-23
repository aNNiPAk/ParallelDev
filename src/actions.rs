use std::fs;
use std::io;
use std::path::Path;

pub fn discover_npm_scripts(repository: &Path) -> io::Result<Vec<String>> {
    let manifest = repository.join("Client").join("package.json");
    let contents = match fs::read_to_string(manifest) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let manifest: serde_json::Value = serde_json::from_str(&contents)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let Some(scripts) = manifest
        .get("scripts")
        .and_then(serde_json::Value::as_object)
    else {
        return Ok(Vec::new());
    };

    Ok(scripts
        .keys()
        .filter(|name| is_safe_npm_script_name(name))
        .cloned()
        .collect())
}

pub fn worktree_has_npm_script(worktree: &Path, script: &str) -> io::Result<bool> {
    if !is_safe_npm_script_name(script) {
        return Ok(false);
    }
    Ok(discover_npm_scripts(worktree)?
        .iter()
        .any(|name| name == script))
}

pub fn is_safe_npm_script_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":@._/-".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempTree(std::path::PathBuf);

    impl TempTree {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "ParallelDev-Npm-Manifest-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("Client")).unwrap();
            Self(root)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn discovers_client_package_scripts_and_rejects_shell_metacharacters() {
        let root = TempTree::new();
        fs::write(
            root.0.join("Client/package.json"),
            r#"{"scripts":{"build":"vite build","test:unit":"vitest","bad&name":"echo"}}"#,
        )
        .unwrap();

        assert_eq!(
            discover_npm_scripts(&root.0).unwrap(),
            ["build", "test:unit"]
        );
        assert!(worktree_has_npm_script(&root.0, "build").unwrap());
        assert!(!worktree_has_npm_script(&root.0, "missing").unwrap());
    }

    #[test]
    fn missing_client_package_manifest_has_no_scripts() {
        let root = TempTree::new();
        assert!(discover_npm_scripts(&root.0).unwrap().is_empty());
    }
}
