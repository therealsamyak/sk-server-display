use anyhow::{Result, ensure};
use windows::{
    Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_NO_INSTANCE, PDH_CSTATUS_VALID_DATA, PDH_HCOUNTER,
        PDH_HQUERY, PDH_MORE_DATA, PDH_NO_DATA, PDH_RAW_COUNTER_ITEM_W, PdhAddEnglishCounterW,
        PdhCloseQuery, PdhCollectQueryData, PdhGetRawCounterArrayW, PdhOpenQueryW,
    },
    core::{HSTRING, PCWSTR},
};

struct Query(PDH_HQUERY);

impl Drop for Query {
    #[expect(unsafe_code, reason = "performance counters are a Win32 API")]
    fn drop(&mut self) {
        // SAFETY: this value owns the open query.
        unsafe { PdhCloseQuery(self.0) };
    }
}

fn check(status: u32) -> Result<()> {
    ensure!(status == 0, "performance counter error {status:#010x}");
    Ok(())
}

/// Busy time of all GPU engines. A process that does not use the GPU has no counter.
#[expect(unsafe_code, reason = "performance counters are a Win32 API")]
pub(super) fn busy_ns(pid: u32) -> Result<u64> {
    let path = HSTRING::from(format!(r"\GPU Engine(pid_{pid}_*)\Running Time"));
    let mut handle = PDH_HQUERY::default();
    // SAFETY: a null data source selects live data.
    check(unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) })?;
    let query = Query(handle);
    let mut counter = PDH_HCOUNTER::default();
    // SAFETY: the query is open, and `path` is a terminated string.
    check(unsafe { PdhAddEnglishCounterW(query.0, &path, 0, &mut counter) })?;
    // SAFETY: the query is open.
    let collected = unsafe { PdhCollectQueryData(query.0) };
    if collected == PDH_NO_DATA || collected == PDH_CSTATUS_NO_INSTANCE {
        return Ok(0);
    }
    check(collected)?;
    let (mut bytes, mut count) = (0, 0);
    // SAFETY: with no buffer, the call only reports the size that it needs.
    let sized = unsafe { PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, None) };
    if sized != PDH_MORE_DATA {
        return Ok(0);
    }
    // The buffer holds the items and then their names, so count whole items.
    let length = usize::try_from(bytes)?.div_ceil(size_of::<PDH_RAW_COUNTER_ITEM_W>());
    let mut items = vec![PDH_RAW_COUNTER_ITEM_W::default(); length];
    // SAFETY: the buffer is aligned for its items and has at least `bytes` bytes.
    check(unsafe {
        PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, Some(items.as_mut_ptr()))
    })?;
    items.truncate(usize::try_from(count)?);
    let ticks: i64 = items
        .iter()
        .map(|item| item.RawValue)
        .filter(|value| [PDH_CSTATUS_VALID_DATA, PDH_CSTATUS_NEW_DATA].contains(&value.CStatus))
        .map(|value| value.FirstValue)
        .sum();
    // One tick is 100 ns.
    Ok(u64::try_from(ticks)? * 100)
}
