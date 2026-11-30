//! Types and functions of the unwinding ABI (ARM EHABI §7).

#![allow(non_snake_case)]

use crate::vrs::{Vrs, PC};
use core::{ffi::c_void, marker::PhantomData};

/// `_Unwind_Reason_Code`
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnwindReasonCode(pub u32);

impl UnwindReasonCode {
    /// `_URC_OK` (`_URC_NO_REASON`)
    pub const NO_REASON: Self = Self(0);
    /// `_URC_FOREIGN_EXCEPTION_CAUGHT`
    pub const FOREIGN_EXCEPTION_CAUGHT: Self = Self(1);
    /// `_URC_END_OF_STACK`
    pub const END_OF_STACK: Self = Self(5);
    /// `_URC_HANDLER_FOUND`
    pub const HANDLER_FOUND: Self = Self(6);
    /// `_URC_INSTALL_CONTEXT`
    pub const INSTALL_CONTEXT: Self = Self(7);
    /// `_URC_CONTINUE_UNWIND`
    pub const CONTINUE_UNWIND: Self = Self(8);
    /// `_URC_FAILURE`
    pub const FAILURE: Self = Self(9);
}

/// `_Unwind_State`: the reason to call a personality routine.
pub type UnwindState = u32;

/// Phase 1: unwind the frame virtually, and look for a handler.
pub const US_VIRTUAL_UNWIND_FRAME: UnwindState = 0;
/// Phase 2: run a cleanup or a handler, or unwind the frame.
pub const US_UNWIND_FRAME_STARTING: UnwindState = 1;
/// Phase 2: unwind the frame after a cleanup (`_Unwind_Resume`).
pub const US_UNWIND_FRAME_RESUME: UnwindState = 2;
/// The mask of the above.
pub const US_ACTION_MASK: UnwindState = 3;
/// A forced unwind (e.g. a backtrace).
pub const US_FORCE_UNWIND: UnwindState = 8;

/// The context of a frame: the virtual register set.
#[repr(transparent)]
pub struct UnwindContext<'a> {
    pub(crate) vrs: Vrs,
    _marker: PhantomData<&'a ()>,
}

impl UnwindContext<'_> {
    pub(crate) fn from_vrs(vrs: &mut Vrs) -> &mut Self {
        unsafe { &mut *(vrs as *mut Vrs as *mut Self) }
    }
}

/// The propagation barrier cache of [`UnwindControlBlock`].
#[repr(C)]
#[derive(Debug, Default)]
pub struct BarrierCache {
    /// The stack pointer of the frame of the handler.
    pub sp: u32,
    pub bitpattern: [u32; 5],
}

/// The personality routine cache of [`UnwindControlBlock`].
#[repr(C)]
#[derive(Debug, Default)]
pub struct PrCache {
    /// The start of the function.
    pub fnstart: u32,
    /// The entry of the exception handling table.
    pub ehtp: u32,
    pub additional: u32,
    pub reserved1: u32,
}

/// `_Unwind_Control_Block`: the exception object.
#[repr(C, align(8))]
#[derive(Debug)]
pub struct UnwindControlBlock {
    pub exception_class: u64,
    pub exception_cleanup: Option<unsafe extern "C" fn(UnwindReasonCode, *mut UnwindControlBlock)>,
    /// Private to the unwinder. `unwinder_cache[1]` is the personality
    /// routine of the frame whose cleanup is running.
    pub unwinder_cache: [u32; 5],
    pub barrier_cache: BarrierCache,
    /// `cleanup_cache[0]` is the call site of the frame whose cleanup is
    /// running.
    pub cleanup_cache: [u32; 4],
    pub pr_cache: PrCache,
}

const _: () = assert!(core::mem::size_of::<UnwindControlBlock>() == 88);

impl UnwindControlBlock {
    pub const fn new(exception_class: u64) -> Self {
        Self {
            exception_class,
            exception_cleanup: None,
            unwinder_cache: [0; 5],
            barrier_cache: BarrierCache {
                sp: 0,
                bitpattern: [0; 5],
            },
            cleanup_cache: [0; 4],
            pr_cache: PrCache {
                fnstart: 0,
                ehtp: 0,
                additional: 0,
                reserved1: 0,
            },
        }
    }
}

/// The exception object (the same name as the `unwinding` crate).
pub type UnwindException = UnwindControlBlock;

/// A personality routine.
pub type PersonalityRoutine = unsafe extern "C" fn(
    UnwindState,
    *mut UnwindControlBlock,
    *mut UnwindContext<'_>,
) -> UnwindReasonCode;

/// A callback of [`_Unwind_Backtrace`].
pub type UnwindTraceFn = extern "C" fn(&UnwindContext<'_>, *mut c_void) -> UnwindReasonCode;

/// The return address of the frame (without the Thumb bit).
pub fn _Unwind_GetIP(ctx: &UnwindContext<'_>) -> usize {
    (ctx.vrs.core[PC] & !1) as usize
}

/// Get the core register `index`.
pub fn _Unwind_GetGR(ctx: &UnwindContext<'_>, index: usize) -> usize {
    ctx.vrs.core[index] as usize
}

/// Set the core register `index`.
pub fn _Unwind_SetGR(ctx: &mut UnwindContext<'_>, index: usize, value: usize) {
    ctx.vrs.core[index] = value as u32;
}

/// Set the address to resume at (Thumb).
pub fn _Unwind_SetIP(ctx: &mut UnwindContext<'_>, value: usize) {
    ctx.vrs.core[PC] = value as u32 | 1;
}

extern "C" {
    /// Raise an exception. It returns only if no handler is found, or an
    /// error occurs.
    pub fn _Unwind_RaiseException(ucbp: *mut UnwindControlBlock) -> UnwindReasonCode;

    /// Resume unwinding after a cleanup. It is called by landing pads.
    pub fn _Unwind_Resume(ucbp: *mut UnwindControlBlock) -> !;

    fn ehabi_unwind_backtrace_entry(trace: UnwindTraceFn, arg: *mut c_void) -> UnwindReasonCode;
}

/// Call `trace` for each frame from the caller.
///
/// `arg` is not dereferenced, but only passed to `trace`.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn _Unwind_Backtrace(trace: UnwindTraceFn, arg: *mut c_void) -> UnwindReasonCode {
    unsafe { ehabi_unwind_backtrace_entry(trace, arg) }
}

/// Delete an exception object by its cleanup function.
///
/// # Safety
///
/// `ucbp` must be a valid exception object.
pub unsafe fn _Unwind_DeleteException(ucbp: *mut UnwindControlBlock) {
    if let Some(cleanup) = (*ucbp).exception_cleanup {
        cleanup(UnwindReasonCode::FOREIGN_EXCEPTION_CAUGHT, ucbp);
    }
}
