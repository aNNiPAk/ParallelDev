use super::pickers::pick_folder;
use crate::git::default_worktree_path;
use crate::model::AppSettings;
use crate::win::{from_wide, wide};
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, DEFAULT_GUI_FONT, GetStockObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "ParallelDevCreateEnvironmentWindow";
const BRANCH_ID: i32 = 3001;
const BASE_ID: i32 = 3002;
const PATH_ID: i32 = 3003;
const BROWSE_ID: i32 = 3004;
const CREATE_ID: i32 = 3005;
const CANCEL_ID: i32 = 3006;

pub struct CreateRequest {
    pub branch: String,
    pub base: Option<String>,
    pub path: PathBuf,
}

struct State {
    is_new: bool,
    worktrees_root: PathBuf,
    branch: HWND,
    base: HWND,
    path: HWND,
    result: Option<CreateRequest>,
}

pub fn show(owner: HWND, settings: &AppSettings, quick_fix: bool) -> Option<CreateRequest> {
    unsafe { register() };
    let mut state = State {
        is_new: quick_fix,
        worktrees_root: settings.worktrees_root.clone(),
        branch: std::ptr::null_mut(),
        base: std::ptr::null_mut(),
        path: std::ptr::null_mut(),
        result: None,
    };
    let class = wide(CLASS);
    let title = wide(if quick_fix {
        "Quick Fix"
    } else {
        "Add Existing Branch"
    });
    let window = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            650,
            270,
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
        set_text(state.base, &settings.default_base_branch);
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
    state.result
}

unsafe fn register() {
    let class = wide(CLASS);
    let descriptor = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(proc),
        hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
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
    let state = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) as *mut State };
    match message {
        WM_CREATE if !state.is_null() => {
            let state = unsafe { &mut *state };
            unsafe {
                label(window, "Branch", 16, 24);
                state.branch = edit(window, BRANCH_ID, 150, 20, 460);
                label(window, "Base branch", 16, 72);
                state.base = edit(window, BASE_ID, 150, 68, 460);
                label(window, "Worktree", 16, 120);
                state.path = edit(window, PATH_ID, 150, 116, 370);
                button(window, "Browse…", BROWSE_ID, 530, 115, 80);
                button(window, "Create", CREATE_ID, 438, 174, 80);
                button(window, "Cancel", CANCEL_ID, 530, 174, 80);
                if !state.is_new {
                    EnableWindow(state.base, 0);
                }
            }
            0
        }
        WM_COMMAND if !state.is_null() => {
            let id = (wparam & 0xffff) as i32;
            let state = unsafe { &mut *state };
            if id == BROWSE_ID {
                if let Some(path) = pick_folder(window, &PathBuf::from(text(state.path))) {
                    set_text(state.path, &path.to_string_lossy());
                }
            } else if id == CREATE_ID {
                let branch = text(state.branch).trim().to_owned();
                let base = text(state.base).trim().to_owned();
                if branch.is_empty() {
                    message_box(window, "Branch is required");
                    return 0;
                }
                let path_text = text(state.path);
                let path = if path_text.trim().is_empty() {
                    match default_worktree_path(&state.worktrees_root, &branch) {
                        Ok(path) => path,
                        Err(error) => {
                            message_box(window, &error);
                            return 0;
                        }
                    }
                } else {
                    PathBuf::from(path_text)
                };
                state.result = Some(CreateRequest {
                    branch,
                    base: state.is_new.then_some(base),
                    path,
                });
                unsafe { DestroyWindow(window) };
            } else if id == CANCEL_ID {
                unsafe { DestroyWindow(window) };
            } else if id == BRANCH_ID
                && ((wparam >> 16) as u16) == EN_CHANGE as u16
                && text(state.path).trim().is_empty()
            {
                if let Ok(path) = default_worktree_path(&state.worktrees_root, &text(state.branch))
                {
                    set_text(state.path, &path.to_string_lossy());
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

unsafe fn make(
    class: &str,
    value: &str,
    style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: HWND,
    id: i32,
) -> HWND {
    let class = wide(class);
    let value = wide(value);
    let control = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            value.as_ptr(),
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
            control,
            WM_SETFONT,
            GetStockObject(DEFAULT_GUI_FONT) as usize,
            1,
        )
    };
    control
}
unsafe fn label(p: HWND, t: &str, x: i32, y: i32) {
    unsafe { make("STATIC", t, WS_CHILD | WS_VISIBLE, x, y, 130, 22, p, 0) };
}
unsafe fn edit(p: HWND, id: i32, x: i32, y: i32, w: i32) -> HWND {
    unsafe {
        make(
            "EDIT",
            "",
            WS_CHILD | WS_VISIBLE | WS_BORDER | ES_AUTOHSCROLL as u32,
            x,
            y,
            w,
            25,
            p,
            id,
        )
    }
}
unsafe fn button(p: HWND, t: &str, id: i32, x: i32, y: i32, w: i32) {
    unsafe {
        make(
            "BUTTON",
            t,
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
            x,
            y,
            w,
            28,
            p,
            id,
        )
    };
}
fn text(w: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(w) };
    let mut b = vec![0; n as usize + 1];
    unsafe { GetWindowTextW(w, b.as_mut_ptr(), b.len() as i32) };
    from_wide(&b).to_string_lossy().into_owned()
}
fn set_text(w: HWND, t: &str) {
    let t = wide(t);
    unsafe { SetWindowTextW(w, t.as_ptr()) };
}
fn message_box(w: HWND, t: &str) {
    let t = wide(t);
    let c = wide("ParallelDev");
    unsafe { MessageBoxW(w, t.as_ptr(), c.as_ptr(), MB_ICONWARNING) };
}
