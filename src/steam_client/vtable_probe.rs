// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Paul <abonnementspaul (at) gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

// Every IClient* slot is an IPC stub that serialises its arguments between two
// guard constants, then loads its own method name with a RIP-relative `lea`
// before dispatching. The name finds a slot after a Steam update inserts
// methods ahead of it, and the serialised arguments reveal its signature.
// Bytes are scanned unaligned, so a match may be a false decode pointing
// anywhere: all reads go through the kernel, which fails cleanly on unmapped
// memory instead of faulting.

use std::ops::Range;
use std::os::raw::c_void;

const STUB_SCAN_LEN: usize = 0x400;

/// Slot within `radius` of `expected` whose stub names `method`, nearest first.
pub unsafe fn find_slot_by_name(
    vtable: *const *const c_void,
    expected: usize,
    radius: usize,
    method: &str,
) -> Option<usize> {
    let mut candidates = std::iter::once(expected).chain((1..=radius).flat_map(|d| {
        [expected.checked_add(d), expected.checked_sub(d)]
            .into_iter()
            .flatten()
    }));
    candidates.find(|&slot| unsafe { slot_is_named(vtable, slot, method) })
}

pub unsafe fn slot_is_named(vtable: *const *const c_void, slot: usize, method: &str) -> bool {
    let mut needle = method.as_bytes().to_vec();
    needle.push(0);
    read_slot(vtable, slot).is_some_and(|stub| stub_names(stub, &needle))
}

/// What a stub serialises between its two guard constants. Strings and a
/// `CSteamID` go through their own serialisers and leave no width behind.
#[derive(Debug, PartialEq, Eq)]
pub struct ArgShape {
    /// Byte count of each fixed-width write, ending with the closing guard's 4.
    pub widths: Vec<u32>,
    /// The first write is loaded through a pointer argument.
    pub first_by_ref: bool,
}

pub unsafe fn arg_shape(vtable: *const *const c_void, slot: usize) -> Option<ArgShape> {
    arg_shape_in(&read_stub(read_slot(vtable, slot)?)?)
}

fn read_slot(vtable: *const *const c_void, slot: usize) -> Option<usize> {
    let mut entry = [0u8; size_of::<usize>()];
    read_own_memory(vtable as usize + slot * size_of::<usize>(), &mut entry)
        .then(|| usize::from_ne_bytes(entry))
        .filter(|&stub| stub != 0)
}

fn stub_names(stub: usize, needle: &[u8]) -> bool {
    let Some(code) = read_stub(stub) else {
        return false;
    };

    // A stub opens with the interface name then its own method name; looking
    // further would run into whatever function follows it in memory.
    let mut found = vec![0u8; needle.len()];
    rip_leas(&code).take(2).any(|(offset, disp)| {
        let target = (stub + offset + 7).wrapping_add_signed(disp);
        read_own_memory(target, &mut found) && found == needle
    })
}

fn arg_shape_in(code: &[u8]) -> Option<ArgShape> {
    // The arguments are serialised before the names are loaded, so stopping
    // at the first `lea` keeps the scan inside this stub.
    let (end, _) = rip_leas(code).next()?;
    let [open, close]: [Range<usize>; 2] = guard_stores(&code[..end]).try_into().ok()?;
    let args = code.get(open.end..close.start)?;
    let writes: Vec<(usize, u32)> = width_immediates(args).collect();
    let first_by_ref = writes
        .first()
        .is_some_and(|&(at, _)| has_deref_load(&args[..at]));
    Some(ArgShape {
        widths: writes.into_iter().map(|(_, width)| width).collect(),
        first_by_ref,
    })
}

fn read_stub(stub: usize) -> Option<Vec<u8>> {
    let mut code = vec![0u8; STUB_SCAN_LEN];
    read_own_memory(stub, &mut code).then_some(code)
}

/// `lea r64, [rip + disp32]` as (offset, disp): REX.W (optionally REX.R), 8D,
/// ModRM mod=00 rm=101.
fn rip_leas(code: &[u8]) -> impl Iterator<Item = (usize, isize)> + '_ {
    code.windows(7)
        .enumerate()
        .filter(|(_, insn)| {
            matches!(insn[0], 0x48 | 0x4c) && insn[1] == 0x8d && insn[2] & 0xc7 == 0x05
        })
        .map(|(offset, insn)| {
            let disp = i32::from_le_bytes([insn[3], insn[4], insn[5], insn[6]]) as isize;
            (offset, disp)
        })
}

/// `mov dword [rsp|rbp + disp], imm32` of a hash-like value, how a stub writes
/// its guard constants. Small values are ordinary locals being zeroed.
fn guard_stores(code: &[u8]) -> Vec<Range<usize>> {
    (0..code.len())
        .filter_map(|i| {
            let insn = &code[i..];
            let (&op, &modrm) = (insn.first()?, insn.get(1)?);
            let (md, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
            if op != 0xc7 || reg != 0 {
                return None;
            }
            let base = match (rm, insn.get(2)) {
                (4, Some(0x24)) => 3,
                (5, _) => 2,
                _ => return None,
            };
            let disp = match md {
                1 => 1,
                2 => 4,
                _ => return None,
            };
            let imm = insn.get(base + disp..base + disp + 4)?;
            let imm = u32::from_le_bytes([imm[0], imm[1], imm[2], imm[3]]);
            (imm >= 0x10000).then_some(i..i + base + disp + 4)
        })
        .collect()
}

// The byte count handed to the serialiser, its third argument.
#[cfg(windows)]
const WIDTH_MOV: &[u8] = &[0x41, 0xb8]; // mov r8d, imm32
#[cfg(not(windows))]
const WIDTH_MOV: &[u8] = &[0xba]; // mov edx, imm32

fn width_immediates(code: &[u8]) -> impl Iterator<Item = (usize, u32)> + '_ {
    code.windows(WIDTH_MOV.len() + 4)
        .enumerate()
        .filter(|(_, insn)| insn.starts_with(WIDTH_MOV))
        .map(|(offset, insn)| {
            let imm = &insn[WIDTH_MOV.len()..];
            (offset, u32::from_le_bytes([imm[0], imm[1], imm[2], imm[3]]))
        })
}

/// `mov r64, [reg]` with no displacement, the read of a by-reference argument.
/// rsp and rbp bases are stack slots, not arguments.
fn has_deref_load(code: &[u8]) -> bool {
    (0..code.len()).any(|i| {
        let insn = &code[i..];
        let (Some(&rex), Some(&0x8b), Some(&modrm)) = (insn.first(), insn.get(1), insn.get(2))
        else {
            return false;
        };
        if !matches!(rex, 0x48 | 0x49 | 0x4c | 0x4d) {
            return false;
        }
        let (md, rm) = (modrm >> 6, modrm & 7);
        // Without REX.B, rm 4 and 5 name rsp and rbp; with it, r12 and r13.
        if matches!(rm, 4 | 5) && rex & 1 == 0 {
            return false;
        }
        let disp_at = if rm == 4 {
            if insn.get(3) != Some(&0x24) {
                return false;
            }
            4
        } else {
            3
        };
        match md {
            0 => rm != 5,
            1 => insn.get(disp_at) == Some(&0),
            _ => false,
        }
    })
}

// Not /proc/self/mem or process_vm_readv: the Snap's AppArmor and seccomp
// profiles deny both. A pipe write from a bad address just returns EFAULT.
#[cfg(unix)]
fn read_own_memory(addr: usize, buf: &mut [u8]) -> bool {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
    }
    let Ok((mut reader, writer)) = std::io::pipe() else {
        return false;
    };
    let written = unsafe { write(writer.as_raw_fd(), addr as *const c_void, buf.len()) };
    drop(writer);
    written == buf.len() as isize && reader.read_exact(buf).is_ok()
}

#[cfg(windows)]
fn read_own_memory(addr: usize, buf: &mut [u8]) -> bool {
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn ReadProcessMemory(
            process: *mut c_void,
            base: *const c_void,
            buf: *mut c_void,
            size: usize,
            read: *mut usize,
        ) -> i32;
    }
    let mut read = 0usize;
    unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const c_void,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut read,
        ) != 0
            && read == buf.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STUB_LEN: usize = 64;

    /// Strings then back-to-back stubs in one buffer, so every `lea` reaches
    /// its target and a scan that overran its stub would see the next one.
    fn image(methods: &[&str]) -> (Vec<u8>, Vec<usize>) {
        let mut buf = b"IClientUser\0".to_vec();
        let method_at: Vec<usize> = methods
            .iter()
            .map(|m| {
                let at = buf.len();
                buf.extend_from_slice(m.as_bytes());
                buf.push(0);
                at
            })
            .collect();
        let mut stubs = Vec::new();
        for &target in &method_at {
            let stub = buf.len();
            buf.resize(stub + STUB_LEN, 0x90);
            for (lea_at, target) in [(stub + 20, 0), (stub + 34, target)] {
                let disp = target as i32 - (lea_at as i32 + 7);
                buf[lea_at..lea_at + 3].copy_from_slice(&[0x4c, 0x8d, 0x05]);
                buf[lea_at + 3..lea_at + 7].copy_from_slice(&disp.to_le_bytes());
            }
            stubs.push(stub);
        }
        buf.resize(buf.len() + STUB_SCAN_LEN, 0);
        (buf, stubs)
    }

    #[test]
    fn reads_mapped_memory_and_rejects_unmapped() {
        let data = *b"GetS";
        let mut buf = [0u8; 4];
        assert!(read_own_memory(data.as_ptr() as usize, &mut buf));
        assert_eq!(buf, data);
        assert!(!read_own_memory(0, &mut buf));
        assert!(!read_own_memory(usize::MAX - 2, &mut buf));
    }

    #[test]
    fn finds_slot_nearest_expected_without_overrunning_stubs() {
        let (buf, stubs) = image(&[
            "BIsSubscribedApp",
            "BIsSubscribedApp",
            "GetSubscribedApps",
            "AckSystemIM",
        ]);
        let vtable: Vec<*const c_void> = stubs.iter().map(|&s| buf[s..].as_ptr().cast()).collect();

        let found = unsafe { find_slot_by_name(vtable.as_ptr(), 1, 2, "GetSubscribedApps") };
        assert_eq!(found, Some(2));
        let out_of_reach = unsafe { find_slot_by_name(vtable.as_ptr(), 0, 1, "GetSubscribedApps") };
        assert_eq!(out_of_reach, None);
    }

    fn width(n: u32) -> Vec<u8> {
        [WIDTH_MOV, &n.to_le_bytes()].concat()
    }

    /// Guard store, `args`, guard store, name `lea`, the shape seen in Steam's stubs.
    fn arg_stub(args: &[u8]) -> Vec<u8> {
        let guard =
            |disp: u8| [&[0xc7, 0x44, 0x24, disp][..], &0x6ba46cddu32.to_le_bytes()].concat();
        // `mov r15, r8` carries a stray C7 byte ahead of the real guards.
        let mut code = vec![0x4d, 0x89, 0xc7];
        code.extend(width(4));
        code.extend(guard(0x14));
        code.extend_from_slice(args);
        code.extend(width(4));
        code.extend(guard(0x18));
        code.extend([0x4c, 0x8d, 0x05, 0, 0, 0, 0]);
        code.extend(width(8));
        code
    }

    #[test]
    fn reads_the_widths_between_the_guards() {
        let shape = |args: &[u8]| arg_shape_in(&arg_stub(args));
        let widths = |w: &[u32], first_by_ref| {
            Some(ArgShape {
                widths: w.to_vec(),
                first_by_ref,
            })
        };

        let app_id_then_u32 = [width(4), vec![0x89, 0x5c, 0x24, 0x18], width(4)].concat();
        assert_eq!(shape(&app_id_then_u32), widths(&[4, 4, 4], false));

        // Steam's newer stubs zero locals between the guards; that is no guard.
        let zeroed_local = [vec![0xc7, 0x44, 0x24, 0x38, 0, 0, 0, 0], width(4)].concat();
        assert_eq!(shape(&zeroed_local), widths(&[4, 4], false));

        let steam_id_then_app_id = [vec![0xe8, 0, 0, 0, 0], width(4)].concat();
        assert_eq!(shape(&steam_id_then_app_id), widths(&[4, 4], false));

        for load in [
            &[0x49, 0x8b, 0x45, 0x00][..], // mov rax, [r13]
            &[0x49, 0x8b, 0x04, 0x24],     // mov rax, [r12]
            &[0x48, 0x8b, 0x03],           // mov rax, [rbx]
        ] {
            let by_ref = [load.to_vec(), width(8), vec![0xb0, 0x01], width(1)].concat();
            assert_eq!(shape(&by_ref), widths(&[8, 1, 4], true));
        }
        for not_an_arg in [
            &[0x48, 0x89, 0xd0][..],   // mov rax, rdx
            &[0x48, 0x8b, 0x43, 0x08], // mov rax, [rbx+8]
            &[0x48, 0x8b, 0x04, 0x24], // mov rax, [rsp]
            &[0x48, 0x8b, 0x45, 0x00], // mov rax, [rbp]
        ] {
            let by_value = [not_an_arg.to_vec(), width(8)].concat();
            assert_eq!(shape(&by_value), widths(&[8, 4], false));
        }

        let third_guard = [
            vec![0xc7, 0x44, 0x24, 0x1c],
            0x12345678u32.to_le_bytes().to_vec(),
        ]
        .concat();
        assert_eq!(shape(&third_guard), None);
        assert_eq!(arg_shape_in(&[0x4c, 0x8d, 0x05, 0, 0, 0, 0]), None);
    }
}
