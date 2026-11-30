//! The personality routine of Rust for ARM EHABI.
//!
//! Reference: `library/std/src/sys/personality/gcc.rs` of Rust.
//!
//! The functions of Rust that have landing pads use the generic model with
//! `rust_eh_personality`. The entry of the exception handling table is
//! the address of the personality routine, the unwind instructions, and the
//! LSDA.

use crate::{
    abi::*,
    exidx::Personality,
    lsda::{find_eh_action, EHAction},
    memory::RawMemory,
    unwinder::unwind_frame,
    vrs::{PC, SP},
};

/// The registers to pass the exception object to the landing pad.
const UNWIND_DATA_REG: (usize, usize) = (0, 1);

/// The generic model of the frame being unwound.
unsafe fn personality_of(ucbp: *mut UnwindControlBlock) -> Personality {
    Personality::Generic {
        routine: 0,
        ehtp: (*ucbp).pr_cache.ehtp,
    }
}

/// On ARM EHABI, the personality routine unwinds its frame by itself before
/// it returns `_URC_CONTINUE_UNWIND`.
unsafe fn continue_unwind(
    ucbp: *mut UnwindControlBlock,
    ctx: *mut UnwindContext<'_>,
) -> UnwindReasonCode {
    unwind_frame(&personality_of(ucbp), &mut (*ctx).vrs)
}

#[lang = "eh_personality"]
unsafe extern "C" fn rust_eh_personality(
    state: UnwindState,
    ucbp: *mut UnwindControlBlock,
    ctx: *mut UnwindContext<'_>,
) -> UnwindReasonCode {
    let action = state & US_ACTION_MASK;
    let search_phase = if action == US_VIRTUAL_UNWIND_FRAME {
        // A backtrace only unwinds the frames.
        if state & US_FORCE_UNWIND != 0 {
            return continue_unwind(ucbp, ctx);
        }
        true
    } else if action == US_UNWIND_FRAME_STARTING {
        false
    } else if action == US_UNWIND_FRAME_RESUME {
        // The cleanup of this frame has finished.
        return continue_unwind(ucbp, ctx);
    } else {
        return UnwindReasonCode::FAILURE;
    };

    let Some(lsda) = personality_of(ucbp).lsda(&RawMemory) else {
        return UnwindReasonCode::FAILURE;
    };

    let func_start = ((*ucbp).pr_cache.fnstart & !1) as usize;

    // The return address is after the call instruction. Look up the call
    // instruction.
    let ip = ((*ctx).vrs.core[PC] & !1) as usize - 1;

    let eh_action = match find_eh_action(lsda as usize as *const u8, func_start, ip) {
        Ok(action) => action,
        Err(_) => return UnwindReasonCode::FAILURE,
    };

    if search_phase {
        match eh_action {
            EHAction::None | EHAction::Cleanup(_) => continue_unwind(ucbp, ctx),
            EHAction::Catch(_) | EHAction::Filter(_) => {
                // The personality routine updates the SP of the barrier
                // cache (ARM EHABI §7.3).
                (*ucbp).barrier_cache.sp = (*ctx).vrs.core[SP];
                UnwindReasonCode::HANDLER_FOUND
            }
            EHAction::Terminate => UnwindReasonCode::FAILURE,
        }
    } else {
        match eh_action {
            EHAction::None => continue_unwind(ucbp, ctx),
            EHAction::Filter(_) if state & US_FORCE_UNWIND != 0 => continue_unwind(ucbp, ctx),
            EHAction::Cleanup(lpad) | EHAction::Catch(lpad) | EHAction::Filter(lpad) => {
                let ctx = &mut *ctx;
                _Unwind_SetGR(ctx, UNWIND_DATA_REG.0, ucbp as usize);
                _Unwind_SetGR(ctx, UNWIND_DATA_REG.1, 0);
                _Unwind_SetIP(ctx, lpad);
                UnwindReasonCode::INSTALL_CONTEXT
            }
            EHAction::Terminate => UnwindReasonCode::FAILURE,
        }
    }
}
