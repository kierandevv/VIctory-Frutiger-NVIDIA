//! Where the card's time goes, by pipeline (`VICTORY_GPU_PROFILE=1`; off by
//! default): every `VICTORY_GPU_PROFILE_EVERY_S` seconds (10), for
//! `VICTORY_GPU_PROFILE_MS` milliseconds (120: a few frames), each draw,
//! dispatch and indirect execution recorded gets a GPU timestamp just before
//! and just after it; then the timestamps are resolved on the queue behind
//! everything sent, read back, and the time between each pair is summed by
//! the pipeline's name and logged, with the sum and the span of the window.
//!
//! A timestamp is written when all the work before it on the queue has
//! finished, so the time between a command's two is what it added to the
//! queue's work: summed, the queue's busy time, whatever ran side by side.
//! Commands of lists recorded in the window but sent after the read-back
//! are not counted (their slots are left out by a check of their values).
//!
//! Why: `nvidia-smi` showed the RTX 5080 95% busy at 128 W of its ~360 in
//! the world (2026-11-30), and a PIX GPU capture of the frame did not replay
//! (device removed): which passes keep the card busy for so little work was
//! not known.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};


use super::*;

/// Timestamps in the heap: two per command.
const SLOTS: u32 = 1 << 17;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_GPU_PROFILE").is_some_and(|v| v == "1" || v == "lists"))
}

/// `VICTORY_GPU_PROFILE=lists`: whole lists are timed instead of commands:
/// one timestamp between every two lists of a submission (and around the
/// sends to copies in the card's memory, a call of their own), each list
/// named by what it is (the title's, a prelude, the card steps, the
/// compare of copies in the card's memory). What lies between two
/// submissions, nothing of ours running on the queue, is the rest of the
/// span. Its window is [`LIST_WINDOW_MS`] (the pool of stamp lists holds a
/// frame or so).
fn lists_mode() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_GPU_PROFILE").is_some_and(|v| v == "lists"))
}

/// Lists of one timestamp each, made once: a list cannot be on the queue
/// twice at once, so each stamp of a window is a list of its own.
const POOL: u32 = 1024;
const LIST_WINDOW_MS: u64 = 50;

fn env_u64(name: &str, unset: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(unset)
}

/// Commands are timed now.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// When the window ends, in ms since [`began`].
static UNTIL: AtomicU64 = AtomicU64::new(0);
/// Slots taken in this window.
static TAKEN: AtomicU32 = AtomicU32::new(0);
/// Frame-rate lines since the last window.
static LINES: AtomicU32 = AtomicU32::new(0);

fn began() -> std::time::Instant {
    static AT: OnceLock<std::time::Instant> = OnceLock::new();
    *AT.get_or_init(std::time::Instant::now)
}

fn now_ms() -> u64 {
    began().elapsed().as_millis() as u64
}

struct Heap {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    signalled: u64,
    /// Ticks a second of the queue's timestamps.
    frequency: u64,
    /// With [`lists_mode`]: list `i` writes timestamp `i`, and the
    /// allocator they were recorded from.
    pool: Vec<ID3D12CommandList>,
    _pool_allocator: Option<ID3D12CommandAllocator>,
}

// SAFETY: D3D12 objects are free-threaded; the list is touched by one thread
// at a time, under `HEAP`'s lock.
unsafe impl Send for Heap {}

static HEAP: Mutex<Option<Heap>> = Mutex::new(None);
/// The heap itself, for recording threads (no lock to take a slot).
static QUERY: OnceLock<Option<ID3D12QueryHeap>> = OnceLock::new();
/// The label of each pair of slots (slot / 2).
static LABELS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

fn query() -> Option<&'static ID3D12QueryHeap> {
    QUERY
        .get_or_init(|| {
            let host = host()?;
            let made = (|| -> windows::core::Result<Heap> {
                // SAFETY: plain creation of objects of our own.
                unsafe {
                    let mut heap: Option<ID3D12QueryHeap> = None;
                    host.device.CreateQueryHeap(
                        &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS, NodeMask: 0 },
                        &mut heap,
                    )?;
                    let heap = heap.ok_or_else(windows::core::Error::empty)?;
                    let mut back: Option<ID3D12Resource> = None;
                    host.device.CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: u64::from(SLOTS) * 8,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut back,
                    )?;
                    let back = back.ok_or_else(windows::core::Error::empty)?;
                    let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let list: ID3D12GraphicsCommandList =
                        host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                    list.Close()?;
                    let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                    let frequency = host.queue.GetTimestampFrequency()?;
                    let (mut pool, mut pool_allocator) = (Vec::new(), None);
                    if lists_mode() {
                        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                        for i in 0..POOL {
                            let list: ID3D12GraphicsCommandList =
                                host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                            list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i);
                            list.Close()?;
                            pool.push(list.cast()?);
                        }
                        pool_allocator = Some(allocator);
                    }
                    Ok(Heap { heap, back, allocator, list, fence, signalled: 0, frequency, pool, _pool_allocator: pool_allocator })
                }
            })();
            match made {
                Ok(made) => {
                    let heap = made.heap.clone();
                    *HEAP.lock().unwrap_or_else(|e| e.into_inner()) = Some(made);
                    tracing::info!("GPU profile by pipeline on (VICTORY_GPU_PROFILE=1)");
                    Some(heap)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "GPU profile: no timestamp heap; off");
                    None
                }
            }
        })
        .as_ref()
}

/// Runs `f`, which records one command into `list`, between two timestamps
/// while a window is open; `label` names it (the pipeline).
pub(crate) fn around<R>(list: &ID3D12GraphicsCommandList, label: impl FnOnce() -> String, f: impl FnOnce() -> R) -> R {
    if !ACTIVE.load(Ordering::Relaxed) || lists_mode() {
        return f();
    }
    if now_ms() >= UNTIL.load(Ordering::Relaxed) {
        ACTIVE.store(false, Ordering::Relaxed);
        return f();
    }
    let Some(heap) = query() else { return f() };
    let at = TAKEN.fetch_add(2, Ordering::Relaxed);
    if at + 2 > SLOTS {
        return f();
    }
    // SAFETY: an open list and a heap of `SLOTS` timestamps.
    unsafe { list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
    let r = f();
    // SAFETY: as above.
    unsafe { list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, at + 1) };
    LABELS.lock().unwrap_or_else(|e| e.into_inner()).push((at / 2, label()));
    r
}

/// Stamp lists' slots and what lies between them: (from slot, to slot,
/// kind).
static INTERVALS: Mutex<Vec<(u32, u32, &'static str)>> = Mutex::new(Vec::new());
/// The pool, for the submitting thread (taken once the heap is made).
static POOL_LISTS: OnceLock<Vec<ID3D12CommandList>> = OnceLock::new();

fn pool() -> Option<&'static [ID3D12CommandList]> {
    query()?;
    let lists = POOL_LISTS.get_or_init(|| {
        HEAP.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|h| h.pool.clone()).unwrap_or_default()
    });
    (!lists.is_empty()).then_some(lists.as_slice())
}

/// Whether a list window is open now (and closes it when its time is up).
fn list_window() -> bool {
    if !lists_mode() || !ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    if now_ms() >= UNTIL.load(Ordering::Relaxed) {
        ACTIVE.store(false, Ordering::Relaxed);
        return false;
    }
    true
}

/// `lists` with a stamp list before the first and after each, while a list
/// window is open; `kinds[i]` names `lists[i]`. `None`: send them as they are.
pub(crate) fn interleaved(lists: &[Option<ID3D12CommandList>], kinds: &[&'static str]) -> Option<Vec<Option<ID3D12CommandList>>> {
    if lists.is_empty() || kinds.len() != lists.len() || !list_window() {
        return None;
    }
    let pool = pool()?;
    let n = lists.len() as u32;
    let first = TAKEN.fetch_add(n + 1, Ordering::Relaxed);
    if first + n + 1 > POOL {
        return None;
    }
    let mut out = Vec::with_capacity(2 * lists.len() + 1);
    out.push(Some(pool[first as usize].clone()));
    let mut intervals = INTERVALS.lock().unwrap_or_else(|e| e.into_inner());
    for (i, list) in lists.iter().enumerate() {
        out.push(list.clone());
        let at = first + i as u32 + 1;
        out.push(Some(pool[at as usize].clone()));
        intervals.push((at - 1, at, kinds[i]));
    }
    Some(out)
}

/// Two stamp lists to send before and after a call of lists of `kind`, while
/// a list window is open.
pub(crate) fn pair(kind: &'static str) -> Option<(ID3D12CommandList, ID3D12CommandList)> {
    if !list_window() {
        return None;
    }
    let pool = pool()?;
    let first = TAKEN.fetch_add(2, Ordering::Relaxed);
    if first + 2 > POOL {
        return None;
    }
    INTERVALS.lock().unwrap_or_else(|e| e.into_inner()).push((first, first + 1, kind));
    Some((pool[first as usize].clone(), pool[first as usize + 1].clone()))
}

/// At each frame-rate line: opens a window now and then, and reads the last
/// one back a line after it closed.
pub(crate) fn line(host: &Host) {
    if !on() {
        return;
    }
    let lines = LINES.fetch_add(1, Ordering::Relaxed) + 1;
    let every = env_u64("VICTORY_GPU_PROFILE_EVERY_S", 10).max(3) as u32;
    if lines == every - 1 && query().is_some() {
        LABELS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        INTERVALS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        TAKEN.store(0, Ordering::Relaxed);
        let ms = if lists_mode() { LIST_WINDOW_MS } else { env_u64("VICTORY_GPU_PROFILE_MS", 120) };
        UNTIL.store(now_ms() + ms, Ordering::Relaxed);
        ACTIVE.store(true, Ordering::Relaxed);
    } else if lines >= every {
        LINES.store(0, Ordering::Relaxed);
        ACTIVE.store(false, Ordering::Relaxed);
        report(host);
    }
}

fn report(host: &Host) {
    let used = TAKEN.load(Ordering::Relaxed).min(SLOTS);
    if used < 2 {
        return;
    }
    let mut guard = HEAP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(h) = guard.as_mut() else { return };
    let values: Vec<u64> = match (|| -> windows::core::Result<Vec<u64>> {
        // SAFETY: our own list, allocator, heap and buffer; the list's last
        // run finished (waited for below, each time).
        unsafe {
            h.allocator.Reset()?;
            h.list.Reset(&h.allocator, None)?;
            h.list.ResolveQueryData(&h.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, used, &h.back, 0);
            h.list.Close()?;
            host.queue.ExecuteCommandLists(&[Some(h.list.cast()?)]);
            h.signalled += 1;
            host.queue.Signal(&h.fence, h.signalled)?;
            let event = windows::Win32::System::Threading::CreateEventW(None, false, false, None)?;
            h.fence.SetEventOnCompletion(h.signalled, event)?;
            windows::Win32::System::Threading::WaitForSingleObject(event, 5000);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
            let range = D3D12_RANGE { Begin: 0, End: used as usize * 8 };
            h.back.Map(0, Some(&range), Some(&mut data))?;
            let v = std::slice::from_raw_parts(data as *const u64, used as usize).to_vec();
            h.back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(v)
        }
    })() {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "GPU profile: read-back failed");
            return;
        }
    };
    let frequency = h.frequency.max(1) as f64;
    drop(guard);
    let ms = |ticks: u64| ticks as f64 * 1000.0 / frequency;
    if lists_mode() {
        report_lists(&values, ms);
        return;
    }
    let labels = std::mem::take(&mut *LABELS.lock().unwrap_or_else(|e| e.into_inner()));
    let mut by: std::collections::HashMap<String, (f64, u32)> = std::collections::HashMap::new();
    let (mut first, mut last, mut sum, mut counted, mut odd) = (u64::MAX, 0u64, 0.0f64, 0u32, 0u32);
    for (pair, label) in labels {
        let (Some(&a), Some(&b)) = (values.get(pair as usize * 2), values.get(pair as usize * 2 + 1)) else { continue };
        // (Slots of lists not sent before the read-back hold anything.)
        if a == 0 || b < a || ms(b - a) > 50.0 {
            odd += 1;
            continue;
        }
        first = first.min(a);
        last = last.max(b);
        let d = ms(b - a);
        sum += d;
        counted += 1;
        let e = by.entry(label).or_default();
        e.0 += d;
        e.1 += 1;
    }
    if counted == 0 {
        return;
    }
    let span = ms(last.saturating_sub(first));
    tracing::info!(
        "GPU profile (VICTORY_GPU_PROFILE): {counted} commands timed ({odd} left out), {sum:.1} ms of the card's time over a span of \
         {span:.1} ms ({:.0}% of it); by pipeline, the most:",
        100.0 * sum / span.max(0.001)
    );
    let mut all: Vec<(String, (f64, u32))> = by.into_iter().collect();
    all.sort_unstable_by(|a, b| b.1.0.total_cmp(&a.1.0));
    for (label, (t, n)) in all.iter().take(30) {
        tracing::info!(
            "GPU profile: {t:>7.2} ms ({:>4.1}%) in {n:>5} commands, {:.3} ms each: {label}",
            100.0 * t / sum.max(0.001),
            t / f64::from(*n)
        );
    }
}

/// [`report`] for [`lists_mode`].
fn report_lists(values: &[u64], ms: impl Fn(u64) -> f64) {
    let intervals = std::mem::take(&mut *INTERVALS.lock().unwrap_or_else(|e| e.into_inner()));
    let mut by: std::collections::HashMap<&'static str, (f64, u32)> = std::collections::HashMap::new();
    let (mut first, mut last, mut sum, mut odd) = (u64::MAX, 0u64, 0.0f64, 0u32);
    for (a, b, kind) in intervals {
        let (Some(&ta), Some(&tb)) = (values.get(a as usize), values.get(b as usize)) else { continue };
        if ta == 0 || tb < ta || ms(tb - ta) > 100.0 {
            odd += 1;
            continue;
        }
        first = first.min(ta);
        last = last.max(tb);
        let d = ms(tb - ta);
        sum += d;
        let e = by.entry(kind).or_default();
        e.0 += d;
        e.1 += 1;
    }
    if first == u64::MAX {
        return;
    }
    let span = ms(last.saturating_sub(first));
    tracing::info!(
        "GPU profile by list (VICTORY_GPU_PROFILE=lists): a span of {span:.1} ms on the queue: {sum:.1} ms in lists of ours and \
         the title's ({:.0}%), {:.1} ms with none of them running ({:.0}%); {odd} left out",
        100.0 * sum / span.max(0.001),
        (span - sum).max(0.0),
        100.0 * (span - sum).max(0.0) / span.max(0.001)
    );
    let mut all: Vec<(&'static str, (f64, u32))> = by.into_iter().collect();
    all.sort_unstable_by(|a, b| b.1.0.total_cmp(&a.1.0));
    for (kind, (t, n)) in all {
        tracing::info!(
            "GPU profile by list: {t:>7.2} ms ({:>4.1}% of the span) in {n:>5} lists, {:.3} ms each: {kind}",
            100.0 * t / span.max(0.001),
            t / f64::from(n)
        );
    }
}
