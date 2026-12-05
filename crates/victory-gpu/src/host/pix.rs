//! A GPU capture taken by PIX for Windows, asked for by us once the game has
//! been in the world for a while (`VICTORY_PIX_CAPTURE=<file.wpix>`; off
//! without it).
//!
//! `pixtool take-capture` takes the frame of the moment it is run, and the
//! world is minutes away from the start. Here, with the game launched by
//! PIX (`pixtool launch victory.exe --command-line="play <exe>"`, which
//! loads `WinPixGpuCapturer.dll` into it), a capture of one frame is asked
//! for through that DLL's `CaptureNextFrame` (what `PIXGpuCaptureNextFrames` calls) once the frame-rate line
//! has said "in the world" (3,000 draws a frame or more) for
//! `VICTORY_PIX_CAPTURE_AFTER_S` lines in a row (60). Without the DLL in the
//! process nothing happens, and it is said once.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static UP: AtomicU32 = AtomicU32::new(0);
static ASKED: AtomicBool = AtomicBool::new(false);

fn file() -> Option<&'static str> {
    static FILE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FILE.get_or_init(|| std::env::var("VICTORY_PIX_CAPTURE").ok().filter(|v| !v.trim().is_empty()))
        .as_deref()
}

fn after() -> u32 {
    std::env::var("VICTORY_PIX_CAPTURE_AFTER_S").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60)
}

/// At each frame-rate line, with its draws per frame.
pub(super) fn tick(draws: f64) {
    let Some(file) = file() else { return };
    if ASKED.load(Ordering::Relaxed) {
        return;
    }
    if draws < 3000.0 {
        UP.store(0, Ordering::Relaxed);
        return;
    }
    if UP.fetch_add(1, Ordering::Relaxed) + 1 < after() {
        return;
    }
    ASKED.store(true, Ordering::Relaxed);
    #[cfg(windows)]
    capture(file);
}

#[cfg(windows)]
fn capture(file: &str) {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::core::{HSTRING, s, w};
    // SAFETY: a module of this process by name, a function of it by name.
    let Ok(module) = (unsafe { GetModuleHandleW(w!("WinPixGpuCapturer.dll")) }) else {
        tracing::warn!("VICTORY_PIX_CAPTURE: WinPixGpuCapturer.dll is not in the process (start the game with pixtool launch); no capture");
        return;
    };
    // SAFETY: as above.
    let Some(next) = (unsafe { GetProcAddress(module, s!("CaptureNextFrame")) }) else {
        tracing::warn!("VICTORY_PIX_CAPTURE: CaptureNextFrame is not in WinPixGpuCapturer.dll; no capture");
        return;
    };
    type Next = unsafe extern "system" fn(*const u16, u32) -> i32;
    // SAFETY: the export's documented signature (`pix3_win.h`).
    let next: Next = unsafe { std::mem::transmute(next) };
    let name = HSTRING::from(file);
    // SAFETY: a NUL-ended wide string that lives through the call.
    let hr = unsafe { next(name.as_ptr(), 1) };
    tracing::info!(file, hr = format_args!("{hr:#x}"), "VICTORY_PIX_CAPTURE: a GPU capture of the next frame asked of PIX");
}
