//! A group on Windows is a job object, which holds every process its leader starts. Each is kept by its leader's id
//! until the leader is reaped, while the leader's handle keeps the id from being given to another process.

use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::{LazyLock, Mutex};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessId, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

static JOBS: LazyLock<Mutex<HashMap<u32, OwnedHandle>>> = LazyLock::new(Mutex::default);

/// A terminal's shell is started on its console by a call Tokio does not make, so it is held by its handle.
pub(crate) enum Child {
    Tokio(Box<tokio::process::Child>),
    Console(OwnedHandle),
}

impl Child {
    pub(super) fn id(&self) -> Option<u32> {
        // SAFETY: the handle is open while it is held.
        self.handle().map(|process| unsafe { GetProcessId(process) }).filter(|&id| id != 0)
    }

    fn handle(&self) -> Option<RawHandle> {
        match self {
            Child::Tokio(child) => child.raw_handle(),
            Child::Console(process) => Some(process.as_raw_handle()),
        }
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let process = match self {
            Child::Tokio(child) => return child.try_wait(),
            Child::Console(process) => process.as_raw_handle(),
        };
        let mut code = 0;
        // SAFETY: the handle is open while it is held, and the call writes only the code.
        match unsafe { WaitForSingleObject(process, 0) == WAIT_OBJECT_0 && GetExitCodeProcess(process, &mut code) != 0 }
        {
            true => Ok(Some(ExitStatus::from_raw(code))),
            false => Ok(None),
        }
    }
}

fn jobs() -> std::sync::MutexGuard<'static, HashMap<u32, OwnedHandle>> {
    JOBS.lock().expect("the jobs are only ever inserted and removed")
}

/// Closing the job ends whatever is still in it.
pub(super) fn adopt(child: &Child) -> io::Result<()> {
    let (Some(id), Some(process)) = (child.id(), child.handle()) else {
        return Err(io::Error::other("the program was reaped as it started"));
    };
    // SAFETY: no attributes and no name are given, and the handle is owned from here on.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just made and nothing else owns it.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    // SAFETY: an all-zero limit is a valid one.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = size_of_val(&limits) as u32;
    // SAFETY: the limits live across the call, which reads `size` bytes of them.
    let assigned = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size,
        ) != 0
            && AssignProcessToJobObject(job.as_raw_handle(), process) != 0
    };
    if !assigned {
        return Err(io::Error::last_os_error());
    }
    jobs().insert(id, job);
    Ok(())
}

pub(super) fn end(leader: u32) {
    if let Some(job) = jobs().get(&leader) {
        // SAFETY: the job is open while it is in the table.
        unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
    }
}

/// Not counting the leader. `None` if the system cannot tell.
pub(super) fn others(leader: u32) -> Option<bool> {
    let active = {
        let jobs = jobs();
        let job = jobs.get(&leader)?;
        // SAFETY: an all-zero count is a valid one.
        let mut counted: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let size = size_of_val(&counted) as u32;
        // SAFETY: the count lives across the call, which writes no more than `size` bytes of it.
        let read = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut counted).cast(),
                size,
                std::ptr::null_mut(),
            )
        };
        (read != 0).then_some(counted.ActiveProcesses)?
    };
    Some(active > u32::from(!exited(leader)))
}

/// As the leader is reaped. Whatever is left in its job is ended.
pub(super) fn forget(leader: u32) {
    jobs().remove(&leader);
}

/// `pid` must be the daemon's child. Leaves it to be reaped.
pub(crate) fn exited(pid: u32) -> bool {
    // SAFETY: OpenProcess takes integers, and the handle it returns is closed below.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return true;
    }
    // SAFETY: the handle is open, and closed once.
    unsafe {
        let exited = WaitForSingleObject(process, 0) == WAIT_OBJECT_0;
        CloseHandle(process);
        exited
    }
}
