use crate::win::OwnedHandle;
use std::io;
use std::mem::{size_of, zeroed};
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, HANDLE, HWND, LPARAM};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList, QueryInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};

pub struct JobObject(OwnedHandle);

impl JobObject {
    pub fn create() -> io::Result<Self> {
        // SAFETY: null security attributes and name request an unnamed job with defaults.
        OwnedHandle::new(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) }).map(Self)
    }

    pub fn assign(&self, process: HANDLE) -> io::Result<()> {
        // SAFETY: both handles are valid during this call.
        if unsafe { AssignProcessToJobObject(self.0.raw(), process) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn has_active_processes(&self) -> io::Result<bool> {
        // SAFETY: the output buffer matches the requested information class.
        unsafe {
            let mut information: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = zeroed();
            if QueryInformationJobObject(
                self.0.raw(),
                JobObjectBasicAccountingInformation,
                &mut information as *mut _ as *mut _,
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(information.ActiveProcesses != 0)
        }
    }

    pub fn process_ids(&self) -> io::Result<Vec<u32>> {
        let mut capacity = 32usize;
        loop {
            let header = 8;
            let mut buffer = vec![0u8; header + capacity * size_of::<usize>()];
            // SAFETY: buffer is writable for its full reported length and the API fills a
            // JOBOBJECT_BASIC_PROCESS_ID_LIST whose variable array follows the header.
            let success = unsafe {
                QueryInformationJobObject(
                    self.0.raw(),
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    std::ptr::null_mut(),
                )
            };
            if success != 0 {
                // The structure starts with two u32 values and then an aligned usize array.
                let assigned = u32::from_ne_bytes(buffer[0..4].try_into().unwrap()) as usize;
                let listed = u32::from_ne_bytes(buffer[4..8].try_into().unwrap()) as usize;
                let count = assigned.min(listed).min(capacity);
                let ids = (0..count)
                    .map(|index| {
                        let offset = header + index * size_of::<usize>();
                        usize::from_ne_bytes(
                            buffer[offset..offset + size_of::<usize>()]
                                .try_into()
                                .unwrap(),
                        ) as u32
                    })
                    .collect();
                return Ok(ids);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                return Err(error);
            }
            capacity *= 2;
        }
    }

    pub fn request_close(&self) -> io::Result<bool> {
        let mut context = CloseContext {
            ids: self.process_ids()?,
            requested: false,
        };
        // SAFETY: context remains valid for the synchronous enumeration.
        unsafe { EnumWindows(Some(close_window), &mut context as *mut _ as LPARAM) };
        Ok(context.requested)
    }

    pub fn terminate(&self, exit_code: u32) -> io::Result<()> {
        // SAFETY: the job handle is valid.
        if unsafe { TerminateJobObject(self.0.raw(), exit_code) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

struct CloseContext {
    ids: Vec<u32>,
    requested: bool,
}

unsafe extern "system" fn close_window(window: HWND, parameter: LPARAM) -> i32 {
    // SAFETY: parameter was created from a mutable CloseContext in request_close.
    let context = unsafe { &mut *(parameter as *mut CloseContext) };
    let mut process_id = 0;
    // SAFETY: process_id is a valid output pointer and window comes from EnumWindows.
    unsafe { GetWindowThreadProcessId(window, &mut process_id) };
    if context.ids.contains(&process_id) {
        // SAFETY: posting WM_CLOSE does not retain any borrowed pointer.
        context.requested |= unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0;
    }
    1
}
