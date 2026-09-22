use crate::win::wide;
use std::io;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
};

pub struct DriveMapping {
    name: Vec<u16>,
    target: Vec<u16>,
    letter: char,
    path: PathBuf,
}

impl DriveMapping {
    pub fn create(letter: char, target: &Path) -> io::Result<Self> {
        let letter = letter.to_ascii_uppercase();
        if !letter.is_ascii_alphabetic() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "drive letter must be A-Z",
            ));
        }
        let path = target.canonicalize()?;
        let name = wide(format!("{letter}:"));
        let target = wide(path.as_os_str());
        // SAFETY: pointers reference nul-terminated UTF-16 buffers for the duration of the call.
        if unsafe { DefineDosDeviceW(DDD_NO_BROADCAST_SYSTEM, name.as_ptr(), target.as_ptr()) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            name,
            target,
            letter,
            path,
        })
    }

    pub fn root(&self) -> String {
        format!("{}:\\", self.letter)
    }

    pub fn target(&self) -> &Path {
        &self.path
    }
}

impl Drop for DriveMapping {
    fn drop(&mut self) {
        // SAFETY: the same buffers used to create the mapping remain alive in self.
        unsafe {
            DefineDosDeviceW(
                DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE | DDD_NO_BROADCAST_SYSTEM,
                self.name.as_ptr(),
                self.target.as_ptr(),
            )
        };
    }
}
