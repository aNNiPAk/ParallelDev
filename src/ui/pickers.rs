use crate::win::{from_wide, wide};
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{HWND, MAX_PATH};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW,
};

pub fn pick_file(owner: HWND, current: &Path) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    if current.exists() {
        let value = wide(current);
        let length = (value.len() - 1).min(buffer.len() - 1);
        buffer[..length].copy_from_slice(&value[..length]);
    }
    let filter = wide("Programs and scripts\0*.exe;*.cmd;*.bat;*.com\0All files\0*.*\0");
    let mut dialog: OPENFILENAMEW = unsafe { zeroed() };
    dialog.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = owner;
    dialog.lpstrFilter = filter.as_ptr();
    dialog.lpstrFile = buffer.as_mut_ptr();
    dialog.nMaxFile = buffer.len() as u32;
    dialog.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    // SAFETY: OPENFILENAMEW and its backing buffers stay valid for the modal call.
    (unsafe { GetOpenFileNameW(&mut dialog) } != 0).then(|| PathBuf::from(from_wide(&buffer)))
}

pub fn pick_folder(owner: HWND, _current: &Path) -> Option<PathBuf> {
    let title = wide("Select folder");
    let mut display = vec![0u16; MAX_PATH as usize];
    let mut browse: BROWSEINFOW = unsafe { zeroed() };
    browse.hwndOwner = owner;
    browse.pszDisplayName = display.as_mut_ptr();
    browse.lpszTitle = title.as_ptr();
    browse.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    // SAFETY: browse and all referenced buffers stay valid for the modal call.
    let item = unsafe { SHBrowseForFolderW(&browse) };
    if item.is_null() {
        return None;
    }
    let mut path = vec![0u16; MAX_PATH as usize];
    // SAFETY: item is a PIDL returned by the shell and path is a MAX_PATH buffer.
    let success = unsafe { SHGetPathFromIDListW(item, path.as_mut_ptr()) } != 0;
    // SAFETY: PIDLs returned by SHBrowseForFolderW are allocated with the COM task allocator.
    unsafe { CoTaskMemFree(item.cast()) };
    success.then(|| PathBuf::from(from_wide(&path)))
}
