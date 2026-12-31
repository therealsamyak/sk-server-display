use std::{
    os::windows::io::{AsHandle as _, AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    process::Child,
};

use anyhow::{Context as _, Result, ensure};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
                QueryInformationJobObject, SetInformationJobObject,
            },
            Performance::{
                PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_NO_INSTANCE, PDH_CSTATUS_VALID_DATA,
                PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PDH_NO_DATA, PDH_RAW_COUNTER_ITEM_W,
                PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetRawCounterArrayW,
                PdhOpenQueryW,
            },
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
            Threading::GetProcessTimes,
        },
    },
    core::{HSTRING, PCWSTR},
};

use super::Memory;

/// Windows reports CPU and GPU times in units of 100 ns.
const TICKS_PER_SECOND: f64 = 1e7;

pub(crate) struct ProcessStats {
    pid: u32,
    process: OwnedHandle,
    /// Counts the CPU time of child processes, and stops them when it closes.
    job: OwnedHandle,
}

impl ProcessStats {
    pub(crate) fn new(child: &Child) -> Result<Self> {
        let process = child.as_handle().try_clone_to_owned()?;
        let job = create_job()?;
        assign_to_job(&job, &process)?;
        Ok(Self {
            pid: child.id(),
            process,
            job,
        })
    }

    /// Returns CPU seconds of the process, then of its child processes.
    pub(crate) fn cpu_seconds(&self) -> Result<[f64; 2]> {
        let own = process_cpu_ticks(&self.process)?;
        let children = job_cpu_ticks(&self.job)?.saturating_sub(own);
        Ok([
            own as f64 / TICKS_PER_SECOND,
            children as f64 / TICKS_PER_SECOND,
        ])
    }

    /// Returns the busy time of all GPU engines for this process.
    pub(crate) fn gpu_busy_ns(&self) -> Result<f64> {
        let path = HSTRING::from(format!(r"\GPU Engine(pid_{}_*)\Running Time", self.pid));
        let ticks = sum_raw_counters(&path)?;
        Ok(ticks as f64 / TICKS_PER_SECOND * 1e9)
    }

    pub(crate) fn memory(&self) -> Result<Memory> {
        let counters = memory_counters(&self.process)?;
        Ok(Memory {
            rss_kib: u32::try_from(counters.WorkingSetSize / 1024)?,
            footprint_kib: u32::try_from(counters.PrivateWorkingSetSize / 1024)?,
            threads: thread_count(self.pid)?,
        })
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

#[expect(unsafe_code, reason = "job objects are a Win32 API")]
fn create_job() -> Result<OwnedHandle> {
    // SAFETY: no security attributes and no name. The new handle is valid and
    // has no other owner.
    let job = unsafe {
        let handle = CreateJobObjectW(None, PCWSTR::null())?;
        OwnedHandle::from_raw_handle(handle.0)
    };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the pointer and the size describe `limits`, which outlives the call.
    unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            u32::try_from(size_of_val(&limits))?,
        )?;
    }
    Ok(job)
}

#[expect(unsafe_code, reason = "job objects are a Win32 API")]
fn assign_to_job(job: &OwnedHandle, process: &OwnedHandle) -> Result<()> {
    // SAFETY: both handles stay open during the call.
    unsafe { AssignProcessToJobObject(raw(job), raw(process)) }
        .context("could not add the app to a job object")
}

fn filetime_ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

#[expect(unsafe_code, reason = "std does not report process CPU times")]
fn process_cpu_ticks(process: &OwnedHandle) -> Result<u64> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the handle stays open, and each pointer is to a local value.
    unsafe {
        GetProcessTimes(
            raw(process),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )?;
    }
    Ok(filetime_ticks(kernel) + filetime_ticks(user))
}

/// CPU ticks of all processes that are or were in the job.
#[expect(unsafe_code, reason = "job objects are a Win32 API")]
fn job_cpu_ticks(job: &OwnedHandle) -> Result<u64> {
    let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: the pointer and the size describe `accounting`.
    unsafe {
        QueryInformationJobObject(
            Some(raw(job)),
            JobObjectBasicAccountingInformation,
            std::ptr::from_mut(&mut accounting).cast(),
            u32::try_from(size_of_val(&accounting))?,
            None,
        )?;
    }
    Ok(u64::try_from(
        accounting.TotalUserTime + accounting.TotalKernelTime,
    )?)
}

#[expect(unsafe_code, reason = "std does not report process memory")]
fn memory_counters(process: &OwnedHandle) -> Result<PROCESS_MEMORY_COUNTERS_EX2> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = u32::try_from(size_of_val(&counters))?;
    // SAFETY: the size tells Windows to fill the extended structure.
    unsafe {
        GetProcessMemoryInfo(raw(process), std::ptr::from_mut(&mut counters).cast(), size)?;
    }
    Ok(counters)
}

#[expect(unsafe_code, reason = "std does not report thread counts")]
fn thread_count(pid: u32) -> Result<u32> {
    // SAFETY: the new snapshot handle is valid and has no other owner.
    let snapshot = unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        OwnedHandle::from_raw_handle(handle.0)
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>())?,
        ..Default::default()
    };
    // SAFETY: `entry` has its size set, and the snapshot stays open.
    let mut next = unsafe { Process32FirstW(raw(&snapshot), &mut entry) };
    while next.is_ok() {
        if entry.th32ProcessID == pid {
            return Ok(entry.cntThreads);
        }
        // SAFETY: as for the first entry.
        next = unsafe { Process32NextW(raw(&snapshot), &mut entry) };
    }
    anyhow::bail!("process {pid} is not in the process snapshot")
}

struct Query(PDH_HQUERY);

impl Drop for Query {
    #[expect(unsafe_code, reason = "performance counters are a Win32 API")]
    fn drop(&mut self) {
        // SAFETY: this value owns the open query.
        unsafe { PdhCloseQuery(self.0) };
    }
}

/// Sums the raw values of all instances that match a counter path. Returns zero
/// when no instance matches, as for a process that does not use the GPU.
#[expect(unsafe_code, reason = "performance counters are a Win32 API")]
fn sum_raw_counters(path: &HSTRING) -> Result<u64> {
    let empty = |status| status == PDH_NO_DATA || status == PDH_CSTATUS_NO_INSTANCE;
    let check = |status: u32| {
        ensure!(status == 0, "performance counter error {status:#010x}");
        Ok(())
    };
    let mut handle = PDH_HQUERY::default();
    // SAFETY: a null data source selects live data.
    check(unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) })?;
    let query = Query(handle);
    let mut counter = PDH_HCOUNTER::default();
    // SAFETY: the query is open, and `path` is a terminated string.
    check(unsafe { PdhAddEnglishCounterW(query.0, path, 0, &mut counter) })?;
    // SAFETY: the query is open.
    let status = unsafe { PdhCollectQueryData(query.0) };
    if empty(status) {
        return Ok(0);
    }
    check(status)?;

    let (mut bytes, mut count) = (0, 0);
    // SAFETY: with no buffer, the call only reports the size that it needs.
    let status = unsafe { PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, None) };
    if empty(status) || status == 0 && count == 0 {
        return Ok(0);
    }
    ensure!(
        status == PDH_MORE_DATA,
        "performance counter error {status:#010x}"
    );
    // The buffer holds the items and then their names, so count whole items.
    let length = usize::try_from(bytes)?.div_ceil(size_of::<PDH_RAW_COUNTER_ITEM_W>());
    let mut items = vec![PDH_RAW_COUNTER_ITEM_W::default(); length];
    // SAFETY: the buffer is aligned for its items and has at least `bytes` bytes.
    check(unsafe {
        PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, Some(items.as_mut_ptr()))
    })?;
    let mut sum = 0;
    for item in items.iter().take(usize::try_from(count)?) {
        let value = item.RawValue;
        if value.CStatus == PDH_CSTATUS_VALID_DATA || value.CStatus == PDH_CSTATUS_NEW_DATA {
            sum += u64::try_from(value.FirstValue)?;
        }
    }
    Ok(sum)
}
