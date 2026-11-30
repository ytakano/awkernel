//! The unwinder (ARM EHABI §7).
//!
//! - Phase 1 (search): unwind the frames virtually, calling the personality
//!   routine of each frame, until a handler is found.
//! - Phase 2 (cleanup): unwind the frames again from the start, and install
//!   the context of each landing pad (a cleanup or the handler). A cleanup
//!   calls `_Unwind_Resume` at its end, which continues phase 2.
//!
//! On ARM EHABI, the personality routine unwinds its frame by itself before
//! it returns `_URC_CONTINUE_UNWIND`.
//!
//! The entries (`_Unwind_RaiseException`, `_Unwind_Resume`, and
//! `_Unwind_Backtrace`) are written in assembly. They save the registers of
//! the caller as the virtual register set (VRS), whose PC is the return
//! address, and call the functions in Rust.

#![allow(non_snake_case)]

use crate::{
    abi::*,
    exidx::{self, Personality},
    memory::RawMemory,
    opcodes,
    vrs::{Vrs, PC, SP},
};
use core::{arch::global_asm, ffi::c_void};

/// The maximum number of frames to unwind.
const MAX_FRAMES: usize = 4096;

extern "C" {
    static __exidx_start: u8;
    static __exidx_end: u8;
}

/// Stop the system. Unwinding cannot continue.
fn abort() -> ! {
    loop {
        unsafe { core::arch::asm!("udf #0xfe") };
    }
}

/// Look up the frame whose return address is `pc`, and fill the
/// personality routine cache of `ucbp`.
///
/// Returns `_URC_END_OF_STACK` if the frame cannot be unwound (no entry, or
/// `EXIDX_CANTUNWIND`).
fn get_eit_entry(ucbp: &mut UnwindControlBlock, pc: u32) -> Result<Personality, UnwindReasonCode> {
    if pc & !1 == 0 {
        return Err(UnwindReasonCode::END_OF_STACK);
    }

    let (start, end) = (
        &raw const __exidx_start as u32,
        &raw const __exidx_end as u32,
    );

    // The return address is after the call instruction. If the call is the
    // last instruction of the function (a call to a function that never
    // returns), the address is in the next function. So, look up the call
    // instruction.
    let entry = exidx::find(&RawMemory, start, end, (pc & !1).wrapping_sub(2))
        .ok_or(UnwindReasonCode::END_OF_STACK)?;
    let personality = entry.personality.ok_or(UnwindReasonCode::END_OF_STACK)?;

    ucbp.pr_cache.fnstart = entry.fn_start;
    ucbp.pr_cache.ehtp = personality.ehtp();
    ucbp.pr_cache.additional = 0;

    Ok(personality)
}

/// Unwind the frame of `personality` by its unwind instructions.
pub(crate) fn unwind_frame(personality: &Personality, vrs: &mut Vrs) -> UnwindReasonCode {
    let Some(mut stream) = personality.opcodes(&RawMemory) else {
        return UnwindReasonCode::FAILURE;
    };

    match opcodes::execute(vrs, &RawMemory, &mut stream) {
        Ok(()) => UnwindReasonCode::CONTINUE_UNWIND,
        Err(_) => UnwindReasonCode::FAILURE,
    }
}

/// The personality routines of the compact model. Rust does not emit
/// descriptors (cleanups of C++), so they only unwind the frame.
unsafe fn compact_personality(
    index: u8,
    _state: UnwindState,
    ucbp: *mut UnwindControlBlock,
    ctx: *mut UnwindContext<'_>,
) -> UnwindReasonCode {
    let personality = Personality::Compact {
        index,
        ehtp: (*ucbp).pr_cache.ehtp,
    };
    unwind_frame(&personality, &mut (*ctx).vrs)
}

#[no_mangle]
pub unsafe extern "C" fn __aeabi_unwind_cpp_pr0(
    state: UnwindState,
    ucbp: *mut UnwindControlBlock,
    ctx: *mut UnwindContext<'_>,
) -> UnwindReasonCode {
    compact_personality(0, state, ucbp, ctx)
}

#[no_mangle]
pub unsafe extern "C" fn __aeabi_unwind_cpp_pr1(
    state: UnwindState,
    ucbp: *mut UnwindControlBlock,
    ctx: *mut UnwindContext<'_>,
) -> UnwindReasonCode {
    compact_personality(1, state, ucbp, ctx)
}

#[no_mangle]
pub unsafe extern "C" fn __aeabi_unwind_cpp_pr2(
    state: UnwindState,
    ucbp: *mut UnwindControlBlock,
    ctx: *mut UnwindContext<'_>,
) -> UnwindReasonCode {
    compact_personality(2, state, ucbp, ctx)
}

/// Call the personality routine of a frame.
unsafe fn call_personality(
    personality: &Personality,
    state: UnwindState,
    ucbp: *mut UnwindControlBlock,
    vrs: &mut Vrs,
) -> UnwindReasonCode {
    let ctx = UnwindContext::from_vrs(vrs) as *mut UnwindContext<'_>;
    match *personality {
        Personality::Compact {
            index: index @ 0..=2,
            ..
        } => compact_personality(index, state, ucbp, ctx),
        Personality::Compact { .. } => UnwindReasonCode::FAILURE,
        Personality::Generic { routine, .. } => {
            let routine: PersonalityRoutine =
                core::mem::transmute((routine | 1) as usize as *const ());
            routine(state, ucbp, ctx)
        }
    }
}

/// Phase 1: look for a handler from `entry`.
unsafe fn phase1(ucbp: *mut UnwindControlBlock, entry: &Vrs) -> UnwindReasonCode {
    let mut vrs = *entry;

    for _ in 0..MAX_FRAMES {
        let personality = match get_eit_entry(&mut *ucbp, vrs.core[PC]) {
            Ok(p) => p,
            Err(code) => return code,
        };

        match call_personality(&personality, US_VIRTUAL_UNWIND_FRAME, ucbp, &mut vrs) {
            UnwindReasonCode::CONTINUE_UNWIND => (),
            UnwindReasonCode::HANDLER_FOUND => return UnwindReasonCode::HANDLER_FOUND,
            _ => return UnwindReasonCode::FAILURE,
        }
    }

    UnwindReasonCode::FAILURE
}

/// Phase 2: unwind the frames, and install the context of a landing pad.
unsafe fn phase2(ucbp: *mut UnwindControlBlock, vrs: &mut Vrs) -> ! {
    for _ in 0..MAX_FRAMES {
        let Ok(personality) = get_eit_entry(&mut *ucbp, vrs.core[PC]) else {
            // Phase 1 found a handler, so this must not happen.
            abort();
        };

        // Save the call site and the personality routine to resume
        // unwinding after a cleanup.
        (*ucbp).cleanup_cache[0] = vrs.core[PC];
        if let Personality::Generic { routine, .. } = personality {
            (*ucbp).unwinder_cache[1] = routine;
        }

        match call_personality(&personality, US_UNWIND_FRAME_STARTING, ucbp, vrs) {
            UnwindReasonCode::CONTINUE_UNWIND => (),
            UnwindReasonCode::INSTALL_CONTEXT => ehabi_unwind_restore_core_regs(vrs),
            _ => abort(),
        }
    }

    abort();
}

/// The body of `_Unwind_RaiseException`.
#[no_mangle]
unsafe extern "C" fn ehabi_unwind_raise(
    ucbp: *mut UnwindControlBlock,
    vrs: *mut Vrs,
) -> UnwindReasonCode {
    (*ucbp).unwinder_cache = [0; 5];
    (*ucbp).barrier_cache = BarrierCache::default();
    (*ucbp).cleanup_cache = [0; 4];

    let code = phase1(ucbp, &*vrs);
    if code != UnwindReasonCode::HANDLER_FOUND {
        return code;
    }

    phase2(ucbp, &mut *vrs)
}

/// The body of `_Unwind_Resume`.
#[no_mangle]
unsafe extern "C" fn ehabi_unwind_resume(ucbp: *mut UnwindControlBlock, vrs: *mut Vrs) -> ! {
    let vrs = &mut *vrs;

    // The landing pad is in the frame of the saved call site.
    vrs.core[PC] = (*ucbp).cleanup_cache[0];

    let routine = (*ucbp).unwinder_cache[1];
    if routine == 0 {
        abort();
    }

    let routine: PersonalityRoutine = core::mem::transmute((routine | 1) as usize as *const ());
    let ctx = UnwindContext::from_vrs(vrs) as *mut UnwindContext<'_>;

    match routine(US_UNWIND_FRAME_RESUME, ucbp, ctx) {
        UnwindReasonCode::CONTINUE_UNWIND => phase2(ucbp, vrs),
        UnwindReasonCode::INSTALL_CONTEXT => ehabi_unwind_restore_core_regs(vrs),
        _ => abort(),
    }
}

/// The body of `_Unwind_Backtrace`.
#[no_mangle]
unsafe extern "C" fn ehabi_unwind_backtrace(
    trace: UnwindTraceFn,
    arg: *mut c_void,
    vrs: *const Vrs,
) -> UnwindReasonCode {
    let mut vrs = *vrs;
    let mut ucb = UnwindControlBlock::new(0);

    for _ in 0..MAX_FRAMES {
        if trace(UnwindContext::from_vrs(&mut vrs), arg) != UnwindReasonCode::NO_REASON {
            return UnwindReasonCode::FAILURE;
        }

        let personality = match get_eit_entry(&mut ucb, vrs.core[PC]) {
            Ok(p) => p,
            Err(code) => return code,
        };

        let (pc, sp) = (vrs.core[PC], vrs.core[SP]);

        let code = call_personality(
            &personality,
            US_VIRTUAL_UNWIND_FRAME | US_FORCE_UNWIND,
            &mut ucb,
            &mut vrs,
        );
        if code != UnwindReasonCode::CONTINUE_UNWIND {
            return UnwindReasonCode::FAILURE;
        }

        // No progress.
        if vrs.core[PC] == pc && vrs.core[SP] == sp {
            return UnwindReasonCode::FAILURE;
        }
    }

    UnwindReasonCode::END_OF_STACK
}

extern "C" {
    /// Restore the registers of `vrs`, and jump to its PC.
    fn ehabi_unwind_restore_core_regs(vrs: *const Vrs) -> !;
}

// The VRS is r0-r15 at offset 0, and d0-d15 at offset 64 (192 bytes).
global_asm!(
    "
.syntax unified
.thumb
.section .text.ehabi_unwind, \"ax\"

// _Unwind_RaiseException(ucbp)
.global _Unwind_RaiseException
.type _Unwind_RaiseException, %function
.thumb_func
_Unwind_RaiseException:
    .fnstart
    .cantunwind
    sub     sp, sp, #192
    stmia   sp, {{r0-r12}}
    add     r1, sp, #192
    str     r1, [sp, #52]       // sp of the caller
    str     lr, [sp, #56]
    str     lr, [sp, #60]       // pc = the return address
    add     r1, sp, #64
    vstmia  r1, {{d0-d15}}
    mov     r1, sp
    bl      ehabi_unwind_raise
    // No handler is found. Return the reason code in r0.
    ldr     lr, [sp, #56]
    add     sp, sp, #192
    bx      lr
    .fnend
.size _Unwind_RaiseException, . - _Unwind_RaiseException

// _Unwind_Resume(ucbp)
.global _Unwind_Resume
.type _Unwind_Resume, %function
.thumb_func
_Unwind_Resume:
    .fnstart
    .cantunwind
    sub     sp, sp, #192
    stmia   sp, {{r0-r12}}
    add     r1, sp, #192
    str     r1, [sp, #52]
    str     lr, [sp, #56]
    str     lr, [sp, #60]
    add     r1, sp, #64
    vstmia  r1, {{d0-d15}}
    mov     r1, sp
    bl      ehabi_unwind_resume
    udf     #0xfe
    .fnend
.size _Unwind_Resume, . - _Unwind_Resume

// ehabi_unwind_backtrace_entry(trace, arg)
.global ehabi_unwind_backtrace_entry
.type ehabi_unwind_backtrace_entry, %function
.thumb_func
ehabi_unwind_backtrace_entry:
    .fnstart
    .cantunwind
    sub     sp, sp, #192
    stmia   sp, {{r0-r12}}
    add     r3, sp, #192
    str     r3, [sp, #52]
    str     lr, [sp, #56]
    str     lr, [sp, #60]
    add     r3, sp, #64
    vstmia  r3, {{d0-d15}}
    mov     r2, sp
    bl      ehabi_unwind_backtrace
    ldr     lr, [sp, #56]
    add     sp, sp, #192
    bx      lr
    .fnend
.size ehabi_unwind_backtrace_entry, . - ehabi_unwind_backtrace_entry

// ehabi_unwind_restore_core_regs(vrs)
//
// The VRS is on the stack below the target SP. Interrupts are disabled until
// all the registers are loaded, because an exception entry below the target
// SP could overwrite the VRS. The PRIMASK of the caller is restored right
// before the jump.
.global ehabi_unwind_restore_core_regs
.type ehabi_unwind_restore_core_regs, %function
.thumb_func
ehabi_unwind_restore_core_regs:
    .fnstart
    .cantunwind
    mrs     r3, primask
    cpsid   i
    add     r1, r0, #64
    vldmia  r1, {{d0-d15}}
    ldr     r1, [r0, #52]       // the target sp
    ldr     r2, [r0, #60]       // the target pc
    orr     r2, r2, #1          // Thumb
    str     r2, [r1, #-4]
    ldr     r2, [r0, #0]        // the target r0
    str     r2, [r1, #-8]
    str     r3, [r1, #-12]      // PRIMASK
    sub     r1, r1, #12
    mov     sp, r1
    ldr     lr, [r0, #56]
    adds    r0, r0, #4
    ldmia   r0, {{r1-r12}}
    pop     {{r0}}
    msr     primask, r0
    pop     {{r0, pc}}
    .fnend
.size ehabi_unwind_restore_core_regs, . - ehabi_unwind_restore_core_regs
"
);
