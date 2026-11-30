//! `begin_panic()` and `catch_unwind()`.
//!
//! Reference: `src/panic.rs` and `src/panicking.rs` of the `unwinding` crate.

use crate::abi::*;
use alloc::boxed::Box;
use core::{any::Any, mem::ManuallyDrop};

/// The exception class of Rust panics.
const RUST_CLASS: u64 = u64::from_ne_bytes(*b"MOZ\0RUST");

/// Identifies the exceptions raised by this crate.
static CANARY: u8 = 0;

#[repr(C)]
struct RustException {
    ucb: UnwindControlBlock,
    canary: *const u8,
    payload: Box<dyn Any + Send>,
}

unsafe extern "C" fn exception_cleanup(_code: UnwindReasonCode, ucbp: *mut UnwindControlBlock) {
    drop(Box::from_raw(ucbp as *mut RustException));
}

/// Start unwinding with `payload`.
///
/// It returns only if no handler is found (e.g. the stack ends at a frame
/// that cannot be unwound), or an error occurs. Then, the exception object
/// has been deleted.
pub fn begin_panic(payload: Box<dyn Any + Send>) -> UnwindReasonCode {
    let mut ucb = UnwindControlBlock::new(RUST_CLASS);
    ucb.exception_cleanup = Some(exception_cleanup);

    let exception = Box::into_raw(Box::new(RustException {
        ucb,
        canary: &CANARY,
        payload,
    }));

    unsafe {
        let code = _Unwind_RaiseException(exception as *mut UnwindControlBlock);
        drop(Box::from_raw(exception));
        code
    }
}

/// Call `f`, and catch a panic in it.
pub fn catch_unwind<R, F: FnOnce() -> R>(f: F) -> Result<R, Box<dyn Any + Send>> {
    #[repr(C)]
    union Data<F, R> {
        f: ManuallyDrop<F>,
        r: ManuallyDrop<R>,
        p: ManuallyDrop<Option<Box<dyn Any + Send>>>,
    }

    let mut data = Data {
        f: ManuallyDrop::new(f),
    };

    let data_ptr = &mut data as *mut _ as *mut u8;

    unsafe {
        return if core::intrinsics::catch_unwind(do_call::<F, R>, data_ptr, do_catch::<F, R>) {
            match ManuallyDrop::into_inner(data.p) {
                Some(payload) => Err(payload),
                None => foreign_exception(),
            }
        } else {
            Ok(ManuallyDrop::into_inner(data.r))
        };
    }

    #[inline]
    fn do_call<F: FnOnce() -> R, R>(data: *mut u8) {
        unsafe {
            let data = &mut *(data as *mut Data<F, R>);
            let f = ManuallyDrop::take(&mut data.f);
            data.r = ManuallyDrop::new(f());
        }
    }

    #[cold]
    fn do_catch<F, R>(data: *mut u8, exception: *mut u8) {
        unsafe {
            let data = &mut *(data as *mut Data<F, R>);
            let exception = exception as *mut RustException;

            if (*exception).ucb.exception_class != RUST_CLASS
                || !core::ptr::eq((*exception).canary, &CANARY)
            {
                _Unwind_DeleteException(exception as *mut UnwindControlBlock);
                data.p = ManuallyDrop::new(None);
                return;
            }

            let exception = Box::from_raw(exception);
            data.p = ManuallyDrop::new(Some(exception.payload));
        }
    }
}

/// An exception not raised by this crate was caught. It cannot be handled.
#[cold]
fn foreign_exception() -> ! {
    loop {
        unsafe { core::arch::asm!("udf #0xfd") };
    }
}
