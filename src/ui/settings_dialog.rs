use super::pickers::{pick_file, pick_folder};
use crate::model::{AppSettings, ApplicationProfile};
use crate::win::{from_wide, wide};
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: &str = "ParallelDevSettingsWindow";
const FIELD_BASE: i32 = 2000;
const BROWSE_BASE: i32 = 2100;
const SAVE_ID: i32 = 2200;
const CANCEL_ID: i32 = 2201;

#[derive(Clone, Copy)]
enum Picker {
    None,
    File,
    Folder,
}

const FIELDS: [(&str, Picker); 12] = [
    ("Repository", Picker::Folder),
    ("Worktrees root", Picker::Folder),
    ("Virtual drive letter", Picker::None),
    ("Default base branch", Picker::None),
    ("Git executable", Picker::File),
    ("Delphi executable", Picker::File),
    ("Delphi arguments", Picker::None),
    ("VS Code executable", Picker::File),
    ("Terminal executable", Picker::File),
    ("Build command", Picker::File),
    ("Build arguments", Picker::None),
    ("Build working directory", Picker::Folder),
];

struct DialogState {
    settings: AppSettings,
    edits: Vec<HWND>,
    accepted: bool,
}

pub fn show(owner: HWND, settings: &AppSettings) -> Option<AppSettings> {
    unsafe { register_class() };
    let mut state = DialogState {
        settings: settings.clone(),
        edits: Vec::new(),
        accepted: false,
    };
    let class = wide(CLASS_NAME);
    let title = wide("ParallelDev Settings");
    // SAFETY: class is registered and state outlives the modal window/message loop.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            760,
            680,
            owner,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            &mut state as *mut _ as *mut _,
        )
    };
    if window.is_null() {
        return None;
    }
    unsafe {
        EnableWindow(owner, 0);
        SetForegroundWindow(window);
    }
    let mut message: MSG = unsafe { zeroed() };
    while unsafe { IsWindow(window) } != 0
        && unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0
    {
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    unsafe {
        EnableWindow(owner, 1);
        SetForegroundWindow(owner);
    }
    state.accepted.then_some(state.settings)
}

unsafe fn register_class() {
    let class = wide(CLASS_NAME);
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let descriptor = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_WINDOW + 1) as _,
        lpszClassName: class.as_ptr(),
        ..unsafe { zeroed() }
    };
    unsafe { RegisterClassExW(&descriptor) };
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam as *const CREATESTRUCTW;
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, (*create).lpCreateParams as isize) };
    }
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) as *mut DialogState };
    match message {
        WM_CREATE if !state.is_null() => {
            unsafe { create_controls(window, &mut *state) };
            0
        }
        WM_COMMAND if !state.is_null() => {
            let state = unsafe { &mut *state };
            let id = (wparam & 0xffff) as i32;
            if id == SAVE_ID {
                match unsafe { collect(state) } {
                    Ok(settings) => unsafe {
                        state.settings = settings;
                        state.accepted = true;
                        DestroyWindow(window);
                    },
                    Err(error) => message_box(window, &error, "Invalid settings", MB_ICONERROR),
                }
            } else if id == CANCEL_ID {
                unsafe { DestroyWindow(window) };
            } else if (BROWSE_BASE..BROWSE_BASE + FIELDS.len() as i32).contains(&id) {
                let index = (id - BROWSE_BASE) as usize;
                let current = PathBuf::from(get_text(state.edits[index]));
                let selected = match FIELDS[index].1 {
                    Picker::File => pick_file(window, &current),
                    Picker::Folder => pick_folder(window, &current),
                    Picker::None => None,
                };
                if let Some(path) = selected {
                    set_text(state.edits[index], &path.to_string_lossy());
                }
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(window) };
            0
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

unsafe fn create_controls(window: HWND, state: &mut DialogState) {
    let values = values(&state.settings);
    for (index, ((label, picker), value)) in FIELDS.iter().zip(values).enumerate() {
        let y = 16 + index as i32 * 48;
        unsafe {
            control(
                "STATIC",
                label,
                WS_CHILD | WS_VISIBLE,
                16,
                y,
                180,
                22,
                window,
                0,
            )
        };
        let width = if matches!(picker, Picker::None) {
            520
        } else {
            440
        };
        let edit = unsafe {
            control(
                "EDIT",
                &value,
                WS_CHILD | WS_VISIBLE | WS_BORDER | ES_AUTOHSCROLL as u32,
                200,
                y - 2,
                width,
                25,
                window,
                FIELD_BASE + index as i32,
            )
        };
        state.edits.push(edit);
        if !matches!(picker, Picker::None) {
            unsafe {
                control(
                    "BUTTON",
                    "Browse…",
                    WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
                    648,
                    y - 3,
                    84,
                    27,
                    window,
                    BROWSE_BASE + index as i32,
                )
            };
        }
    }
    unsafe {
        control(
            "BUTTON",
            "Save",
            WS_CHILD | WS_VISIBLE | BS_DEFPUSHBUTTON as u32,
            556,
            604,
            84,
            30,
            window,
            SAVE_ID,
        )
    };
    unsafe {
        control(
            "BUTTON",
            "Cancel",
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
            648,
            604,
            84,
            30,
            window,
            CANCEL_ID,
        )
    };
}

fn values(settings: &AppSettings) -> Vec<String> {
    let app = |name: &str| settings.application(name).cloned().unwrap_or_default();
    let delphi = app("Delphi");
    let vscode = app("VS Code");
    let terminal = app("Terminal");
    vec![
        settings.repository_path.to_string_lossy().into_owned(),
        settings.worktrees_root.to_string_lossy().into_owned(),
        settings.virtual_drive_letter.to_string(),
        settings.default_base_branch.clone(),
        settings.git_executable.to_string_lossy().into_owned(),
        delphi.executable_path.to_string_lossy().into_owned(),
        delphi.arguments,
        vscode.executable_path.to_string_lossy().into_owned(),
        terminal.executable_path.to_string_lossy().into_owned(),
        settings.build.command.clone(),
        settings.build.arguments.clone(),
        settings.build.working_directory.clone(),
    ]
}

unsafe fn collect(state: &DialogState) -> Result<AppSettings, String> {
    let values: Vec<_> = state.edits.iter().map(|window| get_text(*window)).collect();
    let mut settings = state.settings.clone();
    settings.repository_path = PathBuf::from(&values[0]);
    settings.worktrees_root = PathBuf::from(&values[1]);
    settings.virtual_drive_letter = values[2]
        .chars()
        .next()
        .ok_or("Virtual drive letter is required")?
        .to_ascii_uppercase();
    settings.default_base_branch = values[3].trim().to_owned();
    settings.git_executable = PathBuf::from(&values[4]);
    settings.set_application(ApplicationProfile {
        name: "Delphi".into(),
        executable_path: PathBuf::from(&values[5]),
        arguments: values[6].clone(),
        working_directory: format!("{}:\\", settings.virtual_drive_letter),
    });
    settings.set_application(ApplicationProfile {
        name: "VS Code".into(),
        executable_path: PathBuf::from(&values[7]),
        arguments: format!("{}:\\", settings.virtual_drive_letter),
        working_directory: format!("{}:\\", settings.virtual_drive_letter),
    });
    settings.set_application(ApplicationProfile {
        name: "Terminal".into(),
        executable_path: PathBuf::from(&values[8]),
        arguments: String::new(),
        working_directory: format!("{}:\\", settings.virtual_drive_letter),
    });
    settings.build.command = values[9].clone();
    settings.build.arguments = values[10].clone();
    settings.build.working_directory = values[11].clone();
    crate::settings::validate(&settings).map_err(|error| error.to_string())?;
    Ok(settings)
}

#[allow(clippy::too_many_arguments)]
unsafe fn control(
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    id: i32,
) -> HWND {
    let class = wide(class);
    let text = wide(text);
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            style,
            x,
            y,
            width,
            height,
            parent,
            id as _,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    unsafe {
        SendMessageW(
            window,
            WM_SETFONT,
            GetStockObject(DEFAULT_GUI_FONT) as usize,
            1,
        )
    };
    window
}

fn get_text(window: HWND) -> String {
    let length = unsafe { GetWindowTextLengthW(window) };
    let mut buffer = vec![0u16; length as usize + 1];
    unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    from_wide(&buffer).to_string_lossy().into_owned()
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
