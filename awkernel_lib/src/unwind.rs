use core::any::Any;

#[cfg(feature = "std")]
pub fn catch_unwind<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    use core::panic::AssertUnwindSafe;

    std::panic::catch_unwind(AssertUnwindSafe(f))
}

#[cfg(not(feature = "std"))]
use alloc::boxed::Box;

#[cfg(all(not(feature = "std"), not(feature = "armv8m")))]
pub fn catch_unwind<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    use core::panic::AssertUnwindSafe;

    unwinding::panic::catch_unwind(AssertUnwindSafe(f))
}

/// Armv8-M: panics abort, because there is no unwinder for ARM EHABI yet.
/// So, this just calls `f`.
#[cfg(all(not(feature = "std"), feature = "armv8m"))]
pub fn catch_unwind<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    Ok(f())
}
