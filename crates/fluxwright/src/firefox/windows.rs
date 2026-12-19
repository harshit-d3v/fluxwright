//! Keep the Firefox launcher and content processes in a private kill-on-close job.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use tokio::process::Child;
use windows_sys::Win32::System::JobObjects::*;

pub(super) fn contain(child: &Child) -> io::Result<OwnedHandle> {
    let process = child
        .raw_handle()
        .ok_or_else(|| io::Error::other("missing Firefox handle"))?;
    // SAFETY: the new anonymous job is non-inheritable and owned exactly once.
    // The borrowed process handle remains live through assignment.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

// Windows can retain file handles briefly even after job termination. Retain
// ownership through retries and report persistent deletion failures.
pub(super) fn remove(profile: tempfile::TempDir) -> io::Result<()> {
    for delay in [10, 20, 40, 80, 160, 320, 640, 1000] {
        match std::fs::remove_dir_all(profile.path()) {
            Ok(()) => {
                let _ = profile.keep();
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 145)) => {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            Err(e) => return Err(e),
        }
    }
    profile.close()
}
