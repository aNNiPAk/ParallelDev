use crate::environment::ProcessLauncher;
use crate::model::{ApplicationProfile, DevelopmentEnvironment, EnvironmentStatus};
use crate::win::quote_argument;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub fn run_self_test() -> AnyResult<()> {
    let root = std::env::temp_dir().join(format!(
        "ParallelDev-Rust-PoC-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    let first = root.join("A");
    let second = root.join("B");
    fs::create_dir_all(&first)?;
    fs::create_dir_all(&second)?;
    fs::write(first.join("environment.txt"), "A")?;
    fs::write(second.join("environment.txt"), "B")?;

    let executable = std::env::current_exe()?;
    let launcher = ProcessLauncher::current_executable()?;
    let first_process = launch_probe(&launcher, &executable, &first, "A")?;
    let second_process = launch_probe(&launcher, &executable, &second, "B")?;
    let first_code = first_process.wait()?;
    let second_code = second_process.wait()?;
    let _ = fs::remove_dir_all(&root);
    if first_code != 0 || second_code != 0 {
        return Err(format!("isolation probes failed: A={first_code}, B={second_code}").into());
    }
    println!("PASS: two concurrent R:\\ mappings and child-process inheritance are isolated.");
    Ok(())
}

fn launch_probe(
    launcher: &ProcessLauncher,
    executable: &Path,
    path: &Path,
    expected: &str,
) -> AnyResult<crate::environment::ControlledProcess> {
    let environment = DevelopmentEnvironment {
        branch_name: expected.to_owned(),
        worktree_path: path.to_path_buf(),
        is_primary_worktree: false,
        status: EnvironmentStatus::Starting,
        virtual_drive_letter: 'R',
    };
    let application = ApplicationProfile {
        name: "Isolation probe".to_owned(),
        executable_path: executable.to_path_buf(),
        arguments: format!("--probe R {}", quote_argument(expected).to_string_lossy()),
        working_directory: r"R:\".to_owned(),
    };
    launcher.launch(&environment, &application, None)
}

pub fn run_probe(letter: char, expected: &str, child: bool) -> AnyResult<()> {
    let marker = PathBuf::from(format!("{}:\\environment.txt", letter.to_ascii_uppercase()));
    let actual = fs::read_to_string(&marker)?;
    if actual != expected {
        return Err(format!(
            "{} contained {actual:?}, expected {expected:?}",
            marker.display()
        )
        .into());
    }
    if !child {
        let code = Command::new(std::env::current_exe()?)
            .args(["--child-probe", &letter.to_string(), expected])
            .status()?;
        if !code.success() {
            return Err(format!("child inheritance probe failed with {code}").into());
        }
        // Keep both session hosts alive together long enough to catch namespace collisions.
        thread::sleep(Duration::from_millis(750));
    }
    Ok(())
}
