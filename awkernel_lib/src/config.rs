use core::sync::atomic::{AtomicUsize, Ordering};

static mut STACK_SIZE: usize = 2 * 1024 * 1024; // 2MiB
static mut STACK_START: usize = 256 * 1024 * 1024; // 256MiB

/// Set the stack size.
///
/// # Safety
///
/// This function must be called before at the beginning of the kernel.
pub unsafe fn set_stack_size(size: usize) {
    STACK_SIZE = size;
}

/// Get the stack size.
#[inline(always)]
pub fn get_stack_size() -> usize {
    unsafe { STACK_SIZE }
}

/// Set the stack start.
///
/// # Safety
///
/// This function must be called before at the beginning of the kernel.
pub unsafe fn set_stack_start(start: usize) {
    STACK_START = start;
}

/// Get the stack start.
#[inline(always)]
pub fn get_stack_start() -> usize {
    unsafe { STACK_START }
}

/// The default size of the stack of a thread for preemption.
pub const DEFAULT_THREAD_STACK_SIZE: usize = 2 * 1024 * 1024; // 2MiB

static THREAD_STACK_SIZE: AtomicUsize = AtomicUsize::new(DEFAULT_THREAD_STACK_SIZE);

/// Set the size of the stack of a thread for preemption.
///
/// A preempted task keeps its thread, and the next task runs on another
/// thread, so every task may run on such a thread. The size must be large
/// enough for any task, like the stack of the boot thread.
///
/// This must be called before tasks are executed. It does not change the
/// threads that have already been created.
pub fn set_thread_stack_size(size: usize) {
    THREAD_STACK_SIZE.store(size, Ordering::Relaxed);
}

/// Get the size of the stack of a thread for preemption.
#[inline(always)]
pub fn get_thread_stack_size() -> usize {
    THREAD_STACK_SIZE.load(Ordering::Relaxed)
}
