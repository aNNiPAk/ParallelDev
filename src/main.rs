#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action_state;
mod actions;
mod app;
mod editor_profile;
mod environment;
mod git;
mod logging;
mod model;
mod preparation;
mod settings;
mod ui;
mod verification;
mod win;

fn main() {
    if let Err(error) = logging::initialize() {
        eprintln!("ParallelDev could not initialize logging: {error}");
    }
    logging::install_panic_hook();
    let arguments: Vec<_> = std::env::args_os().collect();
    if arguments.len() == 3 && arguments[1] == "--scenario-test" {
        if let Err(error) = verification::run_worktree_scenario(std::path::Path::new(&arguments[2]))
        {
            eprintln!("FAIL: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.len() == 3 && arguments[1] == "--process-host" {
        let code = match environment::run_process_host(std::path::Path::new(&arguments[2])) {
            Ok(code) => code,
            Err(error) => {
                logging::write("Error", "ProcessHost", error.to_string());
                1
            }
        };
        std::process::exit(code);
    }
    if arguments.len() == 2 && arguments[1] == "--self-test" {
        if let Err(error) = verification::run_self_test() {
            eprintln!("FAIL: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.len() == 4 && (arguments[1] == "--probe" || arguments[1] == "--child-probe") {
        let letter = arguments[2].to_string_lossy().chars().next().unwrap_or('R');
        let expected = arguments[3].to_string_lossy();
        if let Err(error) =
            verification::run_probe(letter, &expected, arguments[1] == "--child-probe")
        {
            eprintln!("Probe failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    logging::write("Information", "Application", "ParallelDev Rust startup");
    if let Err(error) = ui::run() {
        logging::write("Critical", "Application", error.to_string());
        eprintln!("ParallelDev failed: {error}");
        std::process::exit(1);
    }
}
