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

/// Armv8-M: unwinding by ARM EHABI.
#[cfg(all(not(feature = "std"), feature = "armv8m", panic = "unwind"))]
pub fn catch_unwind<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    ehabi_unwind::panic::catch_unwind(f)
}

/// Armv8-M with `-C panic=abort`: a panic stops the system, so this just
/// calls `f`.
#[cfg(all(not(feature = "std"), feature = "armv8m", not(panic = "unwind")))]
pub fn catch_unwind<F, R>(f: F) -> Result<R, Box<dyn Any + Send + 'static>>
where
    F: FnOnce() -> R,
{
    Ok(f())
}
