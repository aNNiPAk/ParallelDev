use super::{create_dialog, settings_dialog};
use crate::environment::{ControlledProcess, ProcessLauncher};
use crate::git::{GitRunner, WorktreeService};
use crate::logging;
use crate::model::{
    AppSettings, ApplicationProfile, DevelopmentEnvironment, EnvironmentStatus, GitWorktree,
};
use crate::settings;
use crate::win::{quote_argument, wide};
use std::collections::HashMap;
use std::error::Error;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "ParallelDevMainWindow";
const LIST_ID: i32 = 1001;
const STATUS_ID: i32 = 1002;
const QUICK_FIX_ID: i32 = 1010;
const ADD_ID: i32 = 1011;
const SETTINGS_ID: i32 = 1012;
const REFRESH_ID: i32 = 1013;
const DELPHI_ID: i32 = 1020;
const VSCODE_ID: i32 = 1021;
const TERMINAL_ID: i32 = 1022;
const BUILD_ID: i32 = 1023;
const EXPLORER_ID: i32 = 1024;
const STOP_ID: i32 = 1025;
const REMOVE_ID: i32 = 1026;
const SHOW_SETTINGS: u32 = WM_APP + 1;

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct State {
    settings_path: PathBuf,
    settings: AppSettings,
    worktrees: Vec<GitWorktree>,
    runtimes: HashMap<String, Vec<ControlledProcess>>,
    list: HWND,
    status: HWND,
}

pub fn run() -> AnyResult<()> {
    // SAFETY: these process/thread initialization calls happen once before any UI is created.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        };
        InitCommonControlsEx(&controls);
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
    }
    unsafe { register() };
    let settings_path = settings::default_path()?;
    let mut loaded = settings::load(&settings_path).unwrap_or_default();
    apply_runtime_defaults(&mut loaded);
    let needs_settings = loaded.repository_path.as_os_str().is_empty();
    let state = Box::new(State {
        settings_path,
        settings: loaded,
        worktrees: Vec::new(),
        runtimes: HashMap::new(),
        list: std::ptr::null_mut(),
        status: std::ptr::null_mut(),
    });
    let state_pointer = Box::into_raw(state);
    let class = wide(CLASS);
    let title = wide("ParallelDev — Rust");
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1000,
            650,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            state_pointer.cast(),
        )
    };
    if window.is_null() {
        unsafe { drop(Box::from_raw(state_pointer)) };
        return Err(std::io::Error::last_os_error().into());
    }
    if needs_settings {
        unsafe { PostMessageW(window, SHOW_SETTINGS, 0, 0) };
    } else {
        if let Err(error) = unsafe { refresh(window, &mut *state_pointer) } {
            logging::write("Error", "Startup", error.to_string());
            message_box(window, &error.to_string(), "ParallelDev", MB_ICONERROR);
        }
    }
    let mut message: MSG = unsafe { zeroed() };
    while unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    // SAFETY: balances the successful or S_FALSE apartment initialization on this thread.
    unsafe { CoUninitialize() };
    Ok(())
}

unsafe fn register() {
    let class = wide(CLASS);
    let descriptor = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(proc),
        hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hIcon: unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) },
        hbrBackground: (COLOR_WINDOW + 1) as _,
        lpszClassName: class.as_ptr(),
        ..unsafe { zeroed() }
    };
    unsafe { RegisterClassExW(&descriptor) };
}

unsafe extern "system" fn proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam as *const CREATESTRUCTW;
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, (*create).lpCreateParams as isize) };
    }
    let pointer = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) as *mut State };
    match message {
        WM_CREATE if !pointer.is_null() => {
            unsafe { create_controls(window, &mut *pointer) };
            0
        }
        WM_SIZE if !pointer.is_null() => {
            unsafe { layout(window, &*pointer) };
            0
        }
        SHOW_SETTINGS if !pointer.is_null() => {
            unsafe { edit_settings(window, &mut *pointer) };
            0
        }
        WM_COMMAND if !pointer.is_null() => {
            let id = (wparam & 0xffff) as i32;
            let state = unsafe { &mut *pointer };
            unsafe { handle_command(window, state, id) };
            0
        }
        WM_DESTROY => {
            if !pointer.is_null() {
                unsafe {
                    SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                    drop(Box::from_raw(pointer));
                }
            }
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

unsafe fn create_controls(window: HWND, state: &mut State) {
    state.list = unsafe {
        control(
            "LISTBOX",
            "",
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | LBS_NOTIFY as u32,
            16,
            64,
            950,
            430,
            window,
            LIST_ID,
        )
    };
    state.status = unsafe {
        control(
            "STATIC",
            "Ready",
            WS_CHILD | WS_VISIBLE,
            16,
            540,
            950,
            24,
            window,
            STATUS_ID,
        )
    };
    let buttons = [
        ("Quick Fix", QUICK_FIX_ID),
        ("+ Environment", ADD_ID),
        ("Settings", SETTINGS_ID),
        ("Refresh", REFRESH_ID),
        ("Delphi", DELPHI_ID),
        ("VS Code", VSCODE_ID),
        ("Terminal", TERMINAL_ID),
        ("Build", BUILD_ID),
        ("Explorer", EXPLORER_ID),
        ("Stop", STOP_ID),
        ("Remove", REMOVE_ID),
    ];
    for (index, (text, id)) in buttons.iter().enumerate() {
        let row = (index / 6) as i32;
        let column = (index % 6) as i32;
        unsafe {
            control(
                "BUTTON",
                text,
                WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
                16 + column * 155,
                12 + row * 510,
                140,
                32,
                window,
                *id,
            )
        };
    }
}

unsafe fn layout(window: HWND, state: &State) {
    let mut area: RECT = unsafe { zeroed() };
    unsafe { GetClientRect(window, &mut area) };
    let width = area.right - area.left;
    let height = area.bottom - area.top;
    unsafe {
        MoveWindow(state.list, 16, 58, width - 32, height - 150, 1);
        MoveWindow(state.status, 16, height - 84, width - 32, 24, 1)
    };
    let second_y = height - 48;
    for (index, id) in [
        DELPHI_ID,
        VSCODE_ID,
        TERMINAL_ID,
        BUILD_ID,
        EXPLORER_ID,
        STOP_ID,
        REMOVE_ID,
    ]
    .iter()
    .enumerate()
    {
        let handle = unsafe { GetDlgItem(window, *id) };
        unsafe { MoveWindow(handle, 16 + index as i32 * 135, second_y, 124, 30, 1) };
    }
}

unsafe fn handle_command(window: HWND, state: &mut State, id: i32) {
    let result: AnyResult<()> = match id {
        SETTINGS_ID => {
            unsafe { edit_settings(window, state) };
            Ok(())
        }
        REFRESH_ID => unsafe { refresh(window, state) },
        QUICK_FIX_ID => create_environment(window, state, true),
        ADD_ID => create_environment(window, state, false),
        DELPHI_ID => launch_named(state, "Delphi", None),
        VSCODE_ID => launch_named(state, "VS Code", None),
        TERMINAL_ID => launch_terminal(state),
        BUILD_ID => launch_build(state),
        EXPLORER_ID => open_explorer(state),
        STOP_ID => stop_selected(window, state),
        REMOVE_ID => remove_selected(window, state),
        _ => Ok(()),
    };
    if let Err(error) = result {
        logging::write("Error", "UI", error.to_string());
        message_box(window, &error.to_string(), "ParallelDev", MB_ICONERROR);
    }
    unsafe { update_list(state) };
}

unsafe fn edit_settings(window: HWND, state: &mut State) {
    if let Some(updated) = settings_dialog::show(window, &state.settings) {
        match settings::save(&state.settings_path, &updated) {
            Ok(()) => {
                state.settings = updated;
                if let Err(error) = unsafe { refresh(window, state) } {
                    message_box(window, &error.to_string(), "Settings", MB_ICONERROR);
                }
            }
            Err(error) => message_box(
                window,
                &error.to_string(),
                "Could not save settings",
                MB_ICONERROR,
            ),
        }
    }
}

unsafe fn refresh(_window: HWND, state: &mut State) -> AnyResult<()> {
    clean_runtimes(state);
    if state.settings.repository_path.as_os_str().is_empty() {
        return Ok(());
    }
    let git = GitRunner::new(
        &state.settings.git_executable,
        &state.settings.repository_path,
    );
    let version = git.version()?;
    let repository_root = git.repository_root()?;
    let branches = git.local_branches()?;
    state.worktrees = git.worktrees()?;
    set_text(
        state.status,
        &format!(
            "{version} — {} branch(es), {} worktree(s) — {} — logs: {}",
            branches.len(),
            state.worktrees.len(),
            repository_root.display(),
            crate::logging::executable_directory()?.display()
        ),
    );
    unsafe { update_list(state) };
    Ok(())
}

fn create_environment(window: HWND, state: &mut State, is_new: bool) -> AnyResult<()> {
    let Some(request) = create_dialog::show(window, &state.settings, is_new) else {
        return Ok(());
    };
    let service = WorktreeService::new(GitRunner::new(
        &state.settings.git_executable,
        &state.settings.repository_path,
    ));
    if let Some(base) = request.base {
        service.create_new(&request.branch, &base, &request.path)?;
    } else {
        service.create_existing(&request.branch, &request.path)?;
    }
    unsafe { refresh(window, state) }?;
    if is_new
        && let Some(index) = state
            .worktrees
            .iter()
            .position(|worktree| same_path(&worktree.path, &request.path))
    {
        unsafe { SendMessageW(state.list, LB_SETCURSEL, index, 0) };
        if state
            .settings
            .application("Delphi")
            .is_some_and(|profile| !profile.executable_path.as_os_str().is_empty())
        {
            launch_named(state, "Delphi", None)?;
        }
    }
    Ok(())
}

fn selected(state: &State) -> AnyResult<(usize, &GitWorktree)> {
    let index = unsafe { SendMessageW(state.list, LB_GETCURSEL, 0, 0) } as i32;
    if index < 0 {
        return Err("Select an environment first".into());
    }
    let index = index as usize;
    Ok((
        index,
        state
            .worktrees
            .get(index)
            .ok_or("Selected environment no longer exists")?,
    ))
}

fn environment(state: &State, worktree: &GitWorktree) -> DevelopmentEnvironment {
    DevelopmentEnvironment {
        branch_name: worktree.branch_name().unwrap_or("(detached)").to_owned(),
        worktree_path: worktree.path.clone(),
        is_primary_worktree: state
            .worktrees
            .first()
            .is_some_and(|first| same_path(&first.path, &worktree.path)),
        status: if state
            .runtimes
            .get(&key(&worktree.path))
            .is_some_and(|items| !items.is_empty())
        {
            EnvironmentStatus::Running
        } else {
            EnvironmentStatus::Stopped
        },
        virtual_drive_letter: state.settings.virtual_drive_letter,
    }
}

fn launch_named(state: &mut State, name: &str, output: Option<PathBuf>) -> AnyResult<()> {
    let (_, worktree) = selected(state)?;
    let environment = environment(state, worktree);
    let mut profile = state
        .settings
        .application(name)
        .cloned()
        .ok_or_else(|| format!("Configure {name} executable in Settings"))?;
    if profile.executable_path.as_os_str().is_empty() {
        return Err(format!("Configure {name} executable in Settings").into());
    }
    if profile.working_directory.trim().is_empty() {
        profile.working_directory = format!("{}:\\", state.settings.virtual_drive_letter);
    }
    if name.eq_ignore_ascii_case("VS Code") {
        let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not defined")?;
        let user_data = PathBuf::from(local)
            .join("ParallelDev")
            .join("VSCode")
            .join(safe_directory_name(&environment.branch_name));
        std::fs::create_dir_all(&user_data)?;
        let target = if profile.arguments.trim().is_empty() {
            format!("{}:\\", state.settings.virtual_drive_letter)
        } else {
            profile.arguments.clone()
        };
        profile.arguments = format!(
            "--new-window --user-data-dir {} {}",
            quote_argument(&user_data).to_string_lossy(),
            target
        );
    }
    let process = ProcessLauncher::current_executable()?.launch(&environment, &profile, output)?;
    set_text(
        state.status,
        &format!("Started {name} as process host {}", process.process_id()),
    );
    state
        .runtimes
        .entry(key(&worktree.path))
        .or_default()
        .push(process);
    Ok(())
}

fn launch_terminal(state: &mut State) -> AnyResult<()> {
    if state.settings.application("Terminal").is_none() {
        state.settings.set_application(ApplicationProfile {
            name: "Terminal".into(),
            executable_path: PathBuf::from("cmd.exe"),
            arguments: String::new(),
            working_directory: format!("{}:\\", state.settings.virtual_drive_letter),
        });
    }
    launch_named(state, "Terminal", None)
}

fn launch_build(state: &mut State) -> AnyResult<()> {
    if state.settings.build.command.trim().is_empty() {
        return Err("Configure Build command in Settings".into());
    }
    let command = PathBuf::from(&state.settings.build.command);
    let extension = command
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let profile = if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    {
        ApplicationProfile {
            name: "Build".into(),
            executable_path: PathBuf::from("cmd.exe"),
            arguments: format!(
                "/d /s /c \"{} {}\"",
                quote_argument(&command).to_string_lossy(),
                state.settings.build.arguments
            ),
            working_directory: state.settings.build.working_directory.clone(),
        }
    } else {
        ApplicationProfile {
            name: "Build".into(),
            executable_path: command,
            arguments: state.settings.build.arguments.clone(),
            working_directory: state.settings.build.working_directory.clone(),
        }
    };
    let (_, worktree) = selected(state)?;
    let environment = environment(state, worktree);
    let log = crate::logging::build_log_path()?;
    let process =
        ProcessLauncher::current_executable()?.launch(&environment, &profile, Some(log.clone()))?;
    state
        .runtimes
        .entry(key(&worktree.path))
        .or_default()
        .push(process);
    set_text(state.status, &format!("Build started — {}", log.display()));
    Ok(())
}

fn open_explorer(state: &State) -> AnyResult<()> {
    let (_, worktree) = selected(state)?;
    let verb = wide("open");
    let file = wide("explorer.exe");
    let arguments = wide(quote_argument(&worktree.path));
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            arguments.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        Err(format!("Explorer failed ({result})").into())
    } else {
        Ok(())
    }
}

fn stop_selected(window: HWND, state: &mut State) -> AnyResult<()> {
    let (_, worktree) = selected(state)?;
    let runtime_key = key(&worktree.path);
    let Some(processes) = state.runtimes.get(&runtime_key) else {
        return Ok(());
    };
    let mut remains = false;
    for process in processes {
        if !process.request_stop(Duration::from_secs(3))? {
            remains = true;
        }
    }
    if remains {
        let text = wide("Some applications are still running. Force stop them?");
        let title = wide("ParallelDev");
        if unsafe {
            MessageBoxW(
                window,
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONWARNING,
            )
        } == IDYES
        {
            for process in processes {
                process.force_stop()?;
            }
        }
    }
    clean_runtimes(state);
    Ok(())
}

fn remove_selected(window: HWND, state: &mut State) -> AnyResult<()> {
    let (index, worktree) = selected(state)?;
    if index == 0 {
        return Err("The primary worktree cannot be removed".into());
    }
    if state
        .runtimes
        .get(&key(&worktree.path))
        .is_some_and(|items| !items.is_empty())
    {
        return Err("Stop the environment before removing it".into());
    }
    let git = GitRunner::new(
        &state.settings.git_executable,
        &state.settings.repository_path,
    );
    if git.has_changes(&worktree.path)? {
        message_box(
            window,
            "This worktree has modified or untracked files. It was not removed.",
            "ParallelDev",
            MB_ICONWARNING,
        );
        return Ok(());
    }
    WorktreeService::new(git).remove(&worktree.path)?;
    unsafe { refresh(window, state) }
}

fn clean_runtimes(state: &mut State) {
    for items in state.runtimes.values_mut() {
        items.retain(|process| !process.has_exited().unwrap_or(true));
    }
    state.runtimes.retain(|_, items| !items.is_empty());
}

unsafe fn update_list(state: &State) {
    unsafe { SendMessageW(state.list, LB_RESETCONTENT, 0, 0) };
    for (index, worktree) in state.worktrees.iter().enumerate() {
        let running = state
            .runtimes
            .get(&key(&worktree.path))
            .is_some_and(|items| !items.is_empty());
        let branch = worktree.branch_name().unwrap_or("(detached)");
        let kind = if index == 0 { "Primary" } else { "Worktree" };
        let status = if running {
            "● Running"
        } else {
            "○ Stopped"
        };
        let text = wide(format!(
            "{branch}    [{kind}]    {status}    {}:\\ → {}",
            state.settings.virtual_drive_letter,
            worktree.path.display()
        ));
        unsafe { SendMessageW(state.list, LB_ADDSTRING, 0, text.as_ptr() as isize) };
    }
    if !state.worktrees.is_empty() {
        unsafe { SendMessageW(state.list, LB_SETCURSEL, 0, 0) };
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn control(
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: HWND,
    id: i32,
) -> HWND {
    let class = wide(class);
    let text = wide(text);
    let result = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            style,
            x,
            y,
            w,
            h,
            parent,
            id as _,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    unsafe {
        SendMessageW(
            result,
            WM_SETFONT,
            GetStockObject(DEFAULT_GUI_FONT) as usize,
            1,
        )
    };
    result
}
fn set_text(window: HWND, text: &str) {
    let text = wide(text);
    unsafe { SetWindowTextW(window, text.as_ptr()) };
}
fn message_box(owner: HWND, text: &str, title: &str, flags: MESSAGEBOX_STYLE) {
    let text = wide(text);
    let title = wide(title);
    unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), flags) };
}
fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}
fn same_path(left: &Path, right: &Path) -> bool {
    key(left) == key(right)
}

fn safe_directory_name(value: &str) -> String {
    let value: String = value
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            _ => character,
        })
        .collect();
    let value = value.trim_matches([' ', '.', '-']);
    if value.is_empty() {
        "environment"
    } else {
        value
    }
    .to_owned()
}

fn apply_runtime_defaults(settings: &mut AppSettings) {
    if settings.application("Terminal").is_none() {
        settings.set_application(ApplicationProfile {
            name: "Terminal".into(),
            executable_path: PathBuf::from("cmd.exe"),
            arguments: String::new(),
            working_directory: format!("{}:\\", settings.virtual_drive_letter),
        });
    }
    if settings.application("VS Code").is_none()
        && let Some(executable_path) = discover_vs_code()
    {
        settings.set_application(ApplicationProfile {
            name: "VS Code".into(),
            executable_path,
            arguments: format!("{}:\\", settings.virtual_drive_letter),
            working_directory: format!("{}:\\", settings.virtual_drive_letter),
        });
    }
}

fn discover_vs_code() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let roots = [
        local.map(|path| path.join("Programs")),
        program_files,
        program_files_x86,
    ];
    for (directory, executable) in [
        ("Microsoft VS Code", "Code.exe"),
        ("Microsoft VS Code Insiders", "Code - Insiders.exe"),
    ] {
        for root in roots.iter().flatten() {
            let candidate = root.join(directory).join(executable);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
