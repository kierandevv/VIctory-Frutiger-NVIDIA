//! Passes of the title's frame left out, or made lighter, at load (each off unless asked for):
//! work the title does every frame that costs this layer more than it gives without ray
//! tracing, or that a slower PC may trade for frame rate.
//!
//! The places are from JBD's Ghidra notes on game_scarlett_master.exe 1.0.2.1 ("project
//! concordia", PATCH-CATALOG: P1-PUD-1, W2-P48-1, P1-IMP-1, P1-CSM-1..3, P4-XSS-1..2), each
//! checked here against the file. As in [`crate::frame_rate`], nothing of the title's code is
//! kept: every place's bytes are compared by their length and BLAKE3 hash before anything is
//! written, and a group is changed whole or not at all (another build of the title: left alone,
//! and said so).
//!
//! - `VICTORY_SKIP_PUDDLE_DETECT=1`: the wetness pass's puddle detection (`puddleDetectCS`, an
//!   8x8 dispatch, and a 4 KiB read back to the CPU that the title waits for, every frame) is
//!   not called (+0x122e0fd, its only caller). The puddles drawn stay as they are.
//! - `VICTORY_SKIP_RT_PHASE=1`: the render graph's phase 0x48 (ray-traced reflections, the
//!   GI probes' rays and the acceleration structures' builds) is not recorded: its gate's read
//!   (+0x96a629) gives 0. Without the structure builder (`VICTORY_BVH_BUILDER` unset) its
//!   ray-tracing work is dropped here anyway, some 900 indirect executions a frame, after it was
//!   recorded and looked at.
//! - `VICTORY_SKIP_TREE_IMPOSTERS=1`: the batched tree imposters (some 1,100 draws a frame: the
//!   distant trees on the horizon) are not drawn; their pass's setup and teardown stay
//!   (+0x47df9a). Distant trees on the horizon go.
//! - `VICTORY_SHADOW_CASCADES=2`: the sun's shadow map has 2 cascades instead of the 4 the
//!   title forces over its own setting of 3 (+0x97dc50, +0x9807bb, +0x98070a, all three). Shadows
//!   far away get coarser.
//! - `VICTORY_SERIES_S_LOD=1`: the level-of-detail scales the title takes on Series S (objects
//!   go to simpler models nearer, fewer are drawn) while the picture stays the Series X one
//!   (+0x3e574ee, +0x1df5071: their `IsSeriesS()` calls give 1).

/// A change at one place: `len` bytes at image offset `at` whose BLAKE3 hash is `hash`; `code`
/// is written `into` bytes after `at`.
struct Edit {
    at: usize,
    len: usize,
    hash: &'static str,
    into: usize,
    code: &'static [u8],
}

/// A switch and the changes it makes, all or none.
struct Group {
    var: &'static str,
    /// The value that turns it on.
    value: &'static str,
    edits: &'static [Edit],
}

/// `call rel32` (5 bytes) made a no-op.
const NOP5: &[u8] = &[0x90; 5];
/// `call rel32` (5 bytes) made `xor eax, eax`: the call's result is 0.
const ZERO5: &[u8] = &[0x31, 0xc0, 0x90, 0x90, 0x90];
/// `call rel32` (5 bytes) made `mov eax, 1`: the call's result is 1.
const ONE5: &[u8] = &[0xb8, 0x01, 0x00, 0x00, 0x00];

const GROUPS: &[Group] = &[
    Group {
        var: "VICTORY_SKIP_PUDDLE_DETECT",
        value: "1",
        edits: &[Edit {
            at: 0x122e0fd,
            len: 5,
            hash: "e5597c577cb0d00268b24647dbb7a8330e07afc7e551299182a64f2e270b6815",
            into: 0,
            code: NOP5,
        }],
    },
    Group {
        var: "VICTORY_SKIP_RT_PHASE",
        value: "1",
        edits: &[Edit {
            at: 0x96a629,
            len: 5,
            hash: "667e297e95afb0a739c35f150748df667c4367b2c274006056abff9916e96f8a",
            into: 0,
            code: ZERO5,
        }],
    },
    Group {
        var: "VICTORY_SKIP_TREE_IMPOSTERS",
        value: "1",
        edits: &[Edit {
            at: 0x47df9a,
            len: 5,
            hash: "dd1f1a265bfca7accb1999d450f86d1260f958cb613320da82b1235476373172",
            into: 0,
            code: NOP5,
        }],
    },
    Group {
        var: "VICTORY_SHADOW_CASCADES",
        value: "2",
        edits: &[
            // mov ecx, 4 ; cmp eax, 4 ; cmovl ecx, eax: min(4, eax) becomes min(2, eax).
            Edit {
                at: 0x97dc50,
                len: 11,
                hash: "894ee273371abf57a5edb0512bcd37be7fbadf2716769e0484efb0be20fe0003",
                into: 0,
                code: &[0xb9, 0x02, 0x00, 0x00, 0x00, 0x83, 0xf8, 0x02, 0x0f, 0x4c, 0xc8],
            },
            // mov dword [rip+..], 4: its immediate.
            Edit {
                at: 0x9807bb,
                len: 10,
                hash: "b96139550e514ae2a4f158a4efc4c638e5ea127f1256e6cda83cd2a2bf217944",
                into: 6,
                code: &[0x02, 0x00, 0x00, 0x00],
            },
            // mov rcx, 0x3f800000_00000004 (4 cascades, 1.0f): its low word.
            Edit {
                at: 0x98070a,
                len: 10,
                hash: "0e6560e4d1aa58b34f1d3bad828cf83fdbce0adb7f94ef9cf69afeaa0da28571",
                into: 2,
                code: &[0x02, 0x00, 0x00, 0x00],
            },
        ],
    },
    Group {
        var: "VICTORY_SERIES_S_LOD",
        value: "1",
        edits: &[
            Edit {
                at: 0x3e574ee,
                len: 5,
                hash: "e4939bf62e6808d537bea270df37eebb554357b7aed23216333991b140337e3b",
                into: 0,
                code: ONE5,
            },
            Edit {
                at: 0x1df5071,
                len: 5,
                hash: "5f97fb19de3f54633131bc1aa21eab2c6a13df4be0a2d259e4cffaa131efd083",
                into: 0,
                code: ONE5,
            },
        ],
    },
];

/// Whether `var` is set to `value`.
fn asked(var: &str, value: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v.trim() == value)
}

/// Why a group was not changed, if it was not.
fn check(group: &Group, image: &[u8]) -> Result<(), &'static str> {
    for edit in group.edits {
        let end = edit.at.checked_add(edit.len).ok_or("outside the image")?;
        let there = image.get(edit.at..end).ok_or("outside the image")?;
        if edit.into + edit.code.len() > edit.len {
            return Err("a change longer than its place");
        }
        if blake3::hash(there).to_hex().as_str() != edit.hash {
            return Err("the title's bytes there are not the ones expected (another build?)");
        }
    }
    Ok(())
}

/// Makes the changes asked for in the mapped image at `base` (`size` bytes).
///
/// # Safety
///
/// `base..base + size` is the title's mapped image, and nothing of it runs yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    for group in GROUPS.iter().filter(|g| asked(g.var, g.value)) {
        // SAFETY: the mapped image (the caller's word).
        let image = unsafe { std::slice::from_raw_parts(base as *const u8, size) };
        if let Err(why) = check(group, image) {
            tracing::warn!(switch = group.var, why, "a pass of the title not changed");
            println!("{}: not applied: {why}", group.var);
            continue;
        }
        for edit in group.edits {
            let at = base + edit.at + edit.into;
            let len = edit.code.len();
            let mut old = 0;
            // SAFETY: inside the image (checked), made writable for this and put back; nothing
            // runs it yet.
            unsafe {
                if VirtualProtect(at as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                    tracing::warn!(switch = group.var, "Windows would not make the title's code writable");
                    continue;
                }
                std::ptr::copy_nonoverlapping(edit.code.as_ptr(), at as *mut u8, len);
                VirtualProtect(at as *const _, len, old, &mut old);
                FlushInstructionCache(GetCurrentProcess(), at as *const _, len);
            }
        }
        tracing::info!(switch = group.var, places = group.edits.len(), "a pass of the title changed");
        println!("{}: applied ({} places)", group.var, group.edits.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every change fits its place, and no two places of the groups overlap.
    #[test]
    fn changes_fit_and_do_not_overlap() {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for group in GROUPS {
            for edit in group.edits {
                assert!(edit.into + edit.code.len() <= edit.len, "{}", group.var);
                assert_eq!(edit.hash.len(), 64, "{}", group.var);
                for &(a, b) in &spans {
                    assert!(edit.at + edit.len <= a || b <= edit.at, "{} overlaps", group.var);
                }
                spans.push((edit.at, edit.at + edit.len));
            }
        }
    }

    /// Bytes that are not the expected ones are refused, whole group.
    #[test]
    fn other_bytes_are_left_alone() {
        let image = vec![0u8; 0x400_0000];
        for group in GROUPS {
            assert!(check(group, &image).is_err(), "{}", group.var);
        }
    }
}
