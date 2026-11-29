//! Presents with frame generation on a thread of their own
//! (`VICTORY_PRESENT_THREAD=1` or `2`; off unless asked, see [`mode`]).
//!
//! With DLSS Frame Generation the swap chain's Present takes some 5 ms a
//! frame, most of it asleep in Streamline while the frames it makes are
//! paced out (profile5: 15% of the submitting thread). The present is made
//! by the thread that prepares the submissions, which is what limits the
//! frame: in that time no submission is prepared. Here the present call is
//! handed to a thread of its own, as games present from a render thread,
//! and the submitting thread goes on preparing.
//!
//! What frame generation reads (the depth, motion vectors and colours
//! tagged for the frame) is tagged valid until the present: nothing may be
//! put on the queue behind the present's own lists before the present is
//! called, or it could write them first. So whatever is sent to the queue
//! the swap chain presents on waits for the present handed off to return
//! ([`presented`]): the submitting thread prepares the next submission
//! meanwhile, and waits, if it must, only to send it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, IDXGISwapChain3};

/// `VICTORY_PRESENT_THREAD`: 0 (the default) presents on the submitting
/// thread; 1 on a thread of its own, with what is sent to the queue waiting
/// for the present ([`before_send`]); 2 on a thread of its own, with frame
/// generation's inputs copied by Streamline into the present's list when
/// they are tagged, so that nothing sent after waits.
fn mode() -> u32 {
    static MODE: OnceLock<u32> = OnceLock::new();
    *MODE.get_or_init(|| std::env::var("VICTORY_PRESENT_THREAD").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0).min(2))
}

/// Whether presents with frame generation go to their own thread.
pub(crate) fn on() -> bool {
    mode() >= 1
}

/// Whether frame generation's inputs are copied when tagged (mode 2).
pub(crate) fn copies() -> bool {
    mode() == 2
}

/// Before anything is sent to the queue the swap chain presents on: in mode
/// 1, waits for a present handed off ([`presented`]).
pub(crate) fn before_send() {
    if mode() == 1 {
        presented();
    }
}

/// A present handed to the thread.
struct Handed {
    chain: IDXGISwapChain3,
    tearing: bool,
    frame: u64,
    presenting: Option<crate::streamline::Presenting>,
    called: Option<std::time::Instant>,
}

// SAFETY: the swap chain is free-threaded; the frame token is Streamline's,
// used by one thread at a time (the thread takes it over here).
unsafe impl Send for Handed {}

/// A present handed off and not returned yet.
static OUT: AtomicBool = AtomicBool::new(false);
static OUT_LOCK: Mutex<()> = Mutex::new(());
static RETURNED: Condvar = Condvar::new();

/// A present that may tear was refused on the thread: the rest present at
/// the next refresh (as the present on the submitting thread does).
static TEARING_REFUSED: AtomicBool = AtomicBool::new(false);

/// Nanoseconds the queue's users waited for a present handed off, since the
/// last frame-rate line.
pub(crate) static WAITED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn sender() -> &'static Mutex<std::sync::mpsc::Sender<Handed>> {
    static SENDER: OnceLock<Mutex<std::sync::mpsc::Sender<Handed>>> = OnceLock::new();
    SENDER.get_or_init(|| {
        let (send, take) = std::sync::mpsc::channel::<Handed>();
        std::thread::Builder::new()
            .name("victory-present".into())
            .spawn(move || {
                while let Ok(handed) = take.recv() {
                    present(handed);
                    let _out = OUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    OUT.store(false, Ordering::Release);
                    RETURNED.notify_all();
                }
            })
            .expect("the present thread");
        Mutex::new(send)
    })
}

fn present(handed: Handed) {
    let Handed { chain, tearing, frame, presenting, called } = handed;
    let _showing = crate::timeline::span("the host's Present (its own thread)");
    // SAFETY: the swap chain presents its back buffer, whose lists were sent.
    let shown = unsafe { chain.Present(0, if tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) }) };
    if shown.is_err() && tearing {
        tracing::warn!(code = %shown, frame, "a present shown at once was refused; presenting at the next refresh for the rest of the run");
        TEARING_REFUSED.store(true, Ordering::Relaxed);
        // SAFETY: as above.
        let _ = unsafe { chain.Present(0, DXGI_PRESENT(0)) };
    } else if shown.is_err() {
        static ONCE: AtomicBool = AtomicBool::new(false);
        if !ONCE.swap(true, Ordering::Relaxed) {
            tracing::warn!(code = %shown, frame, "a present was refused (logged once)");
        }
    }
    crate::streamline::present_returned(called);
    crate::streamline::present_ends(presenting);
}

/// Hands the present of `frame` to the thread.
pub(crate) fn hand(
    chain: &IDXGISwapChain3,
    tearing: bool,
    frame: u64,
    presenting: Option<crate::streamline::Presenting>,
    called: Option<std::time::Instant>,
) {
    presented();
    OUT.store(true, Ordering::Release);
    let handed = Handed { chain: chain.clone(), tearing, frame, presenting, called };
    if let Err(std::sync::mpsc::SendError(handed)) = sender().lock().unwrap_or_else(|e| e.into_inner()).send(handed) {
        // (No thread: presented here.)
        present(handed);
        OUT.store(false, Ordering::Release);
    }
}

/// Whether a present that may tear was refused on the thread.
pub(crate) fn tearing_refused() -> bool {
    TEARING_REFUSED.load(Ordering::Relaxed)
}

/// Waits for a present handed off to return: before anything is sent to
/// the queue it presents on, and before the swap chain is used again.
pub(crate) fn presented() {
    if !OUT.load(Ordering::Acquire) {
        return;
    }
    let began = std::time::Instant::now();
    let mut out = OUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    while OUT.load(Ordering::Acquire) {
        let (next, timed_out) = RETURNED.wait_timeout(out, std::time::Duration::from_secs(2)).unwrap_or_else(|e| e.into_inner());
        out = next;
        if timed_out.timed_out() && OUT.load(Ordering::Acquire) {
            // Not to hang the title on a present that does not return: what
            // is sent now may run ahead of frame generation's reads.
            static ONCE: AtomicBool = AtomicBool::new(false);
            if !ONCE.swap(true, Ordering::Relaxed) {
                tracing::warn!("a present handed to its own thread did not return in 2 s; sending without waiting for it (logged once)");
            }
            break;
        }
    }
    WAITED.fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
}
