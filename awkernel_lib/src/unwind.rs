use core::{
    any::Any,
    sync::atomic::{AtomicPtr, Ordering},
};

/// Called when [`catch_unwind`] catches a panic.
static PANIC_CAUGHT_FN: AtomicPtr<()> = AtomicPtr::new(empty as *mut ());

fn empty() {}

/// Set the function called when [`catch_unwind`] catches a panic.
///
/// The executor uses it to restore the running task, which is regarded as
/// panicked when a panic starts, if the task catches the panic by itself.
pub fn set_panic_caught_handler(handler: fn()) {
    PANIC_CAUGHT_FN.store(handler as *mut (), Ordering::Relaxed);
}

/// Call `f`, and catch a panic in it.
///
/// If a panic is caught, the handler set by [`set_panic_caught_handler`] is
/// called: the caller continues to run.
pub fn catch_unwind<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    let result = catch_unwind_raw(f);

    if result.is_err() {
        let ptr = PANIC_CAUGHT_FN.load(Ordering::Relaxed);
        let handler = unsafe { core::mem::transmute::<*mut (), fn()>(ptr) };
        handler();
    }

    result
}

// `catch_unwind_raw()`: call `f`, and catch a panic in it, without calling the
// handler of `set_panic_caught_handler()`. It is for the places where the
// panicking context does not continue: the executor, whose task is
// terminated, and the interrupt dispatcher.

#[cfg(feature = "std")]
pub fn catch_unwind_raw<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    use core::panic::AssertUnwindSafe;

    std::panic::catch_unwind(AssertUnwindSafe(f))
}

#[cfg(not(feature = "std"))]
use alloc::boxed::Box;

#[cfg(all(not(feature = "std"), not(feature = "armv8m")))]
pub fn catch_unwind_raw<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    use core::panic::AssertUnwindSafe;

    unwinding::panic::catch_unwind(AssertUnwindSafe(f))
}

/// Armv8-M: unwinding by ARM EHABI.
#[cfg(all(not(feature = "std"), feature = "armv8m", panic = "unwind"))]
pub fn catch_unwind_raw<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    ehabi_unwind::panic::catch_unwind(f)
}

/// Armv8-M with `-C panic=abort`: a panic stops the system, so this just
/// calls `f`.
#[cfg(all(not(feature = "std"), feature = "armv8m", not(panic = "unwind")))]
pub fn catch_unwind_raw<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    Ok(f())
}
