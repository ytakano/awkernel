//! Time keeping.
//!
//! The time keeper wakes up sleeping tasks whose deadlines have passed and
//! rotates PrioritizedRR tasks whose time quanta have expired, by calling
//! [`wake_task()`](super::wake_task).
//!
//! - With two or more CPUs, the primary CPU (CPU 0) runs the time keeper in
//!   its dedicated loop, and [`kick_timekeeper()`] wakes CPU 0 up to make it
//!   re-evaluate the deadlines.
//! - With a single CPU, CPU 0 also runs tasks, so the time keeper is driven
//!   by a one-shot timer (tickless):
//!   - (T1) the timer interrupt calls [`timekeep()`],
//!   - (T2) the idle loop calls [`timekeep()`] before waiting for interrupts,
//!     and
//!   - (T3) [`kick_timekeeper()`] sends the wakeup IRQ to the CPU itself, and
//!     its handler calls [`timekeep()`].
//!
//! A kick must never call [`timekeep()`] inline, because kicks are issued
//! with locks held that [`timekeep()`] may take
//! (e.g. `GLOBAL_WAKE_GET_MUTEX` and `SLEEPING`).

use core::time::Duration;

#[cfg(not(feature = "std"))]
use core::sync::atomic::{AtomicBool, Ordering};

/// The minimum duration passed to the timer.
/// A shorter duration is handled by calling `wake_task()` again.
#[cfg(not(feature = "std"))]
const MIN_TIMER_DURATION: Duration = Duration::from_micros(10);

/// The maximum number of times `wake_task()` is called in a `timekeep()`.
#[cfg(not(feature = "std"))]
const MAX_TIMEKEEP_LOOP: usize = 4;

/// `true` while `timekeep()` is running.
#[cfg(not(feature = "std"))]
static IN_TIMEKEEP: AtomicBool = AtomicBool::new(false);

/// `true` if `kick_timekeeper()` was called while `timekeep()` is running.
#[cfg(not(feature = "std"))]
static KICKED: AtomicBool = AtomicBool::new(false);

/// Make the time keeper re-evaluate the deadlines.
///
/// This must be called after registering a new deadline or enqueuing a task.
/// It never runs the time keeper inline, so it can be called with any lock
/// held and in an interrupt handler.
#[inline]
pub(crate) fn kick_timekeeper() {
    #[cfg(not(feature = "std"))]
    if awkernel_lib::cpu::is_single_cpu() {
        if IN_TIMEKEEP.load(Ordering::Relaxed) {
            // `timekeep()` evaluates the deadlines again before it returns.
            KICKED.store(true, Ordering::Relaxed);
        } else {
            // Defer `timekeep()` to the wakeup IRQ handler.
            let irq = awkernel_lib::interrupt::get_wakeup_irq();
            awkernel_lib::interrupt::send_ipi(irq, awkernel_lib::cpu::cpu_id() as u32);
        }
        return;
    }

    // With two or more CPUs, wake the primary CPU up.
    // On `std`, this notifies `select::wait()` of CPU 0, which is the idle
    // wait of CPU 0 also on a single CPU.
    awkernel_lib::cpu::wake_cpu(0);
}

/// Run the time keeper on a single CPU, and set up the one-shot timer for the
/// next deadline.
///
/// This must be called with no lock of the scheduler held, from the timer
/// interrupt handler, the wakeup IRQ handler, or the thread context of
/// `run_main()`.
///
/// Returns the duration until the next deadline.
#[cfg(not(feature = "std"))]
pub fn timekeep() -> Option<Duration> {
    let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();

    IN_TIMEKEEP.store(true, Ordering::Relaxed);

    let mut dur;
    let mut count = 0;
    loop {
        KICKED.store(false, Ordering::Relaxed);
        dur = super::wake_task();
        count += 1;

        if count >= MAX_TIMEKEEP_LOOP {
            break;
        }

        // A new deadline or a new task may have been registered by the
        // handlers invoked by `wake_task()`, or the next deadline is too close
        // to set up the timer.
        let too_close = matches!(dur, Some(d) if d < MIN_TIMER_DURATION);
        if !KICKED.load(Ordering::Relaxed) && !too_close {
            break;
        }
    }

    IN_TIMEKEEP.store(false, Ordering::Relaxed);

    if awkernel_lib::timer::is_timer_enabled() {
        match dur {
            Some(d) => awkernel_lib::timer::reset(d.max(MIN_TIMER_DURATION)),
            None => awkernel_lib::timer::disable(),
        }
    }

    dur
}

/// Run the time keeper on a single CPU.
///
/// On `std`, there is no timer interrupt, so the time keeper runs only in
/// the context of `run_main()`.
#[cfg(feature = "std")]
pub fn timekeep() -> Option<Duration> {
    super::wake_task()
}

/// Initialize the time keeper on a single CPU.
///
/// This registers the timer interrupt handler (T1) and the wakeup IRQ handler
/// (T3), and enables the IRQs.
///
/// # Safety
///
/// This must be called once on CPU 0 during kernel initialization, only if
/// the system runs on a single CPU.
#[cfg(not(feature = "std"))]
pub unsafe fn init() {
    use alloc::boxed::Box;

    assert!(awkernel_lib::cpu::is_single_cpu());

    fn timekeep_handler() {
        timekeep();
    }

    awkernel_lib::interrupt::set_wakeup_handler(timekeep_handler);
    awkernel_lib::interrupt::enable_irq(awkernel_lib::interrupt::get_wakeup_irq());

    if let Some(irq) = awkernel_lib::timer::irq_id() {
        let callback = Box::new(|_irq| {
            timekeep();
        });

        if awkernel_lib::interrupt::register_handler(irq, "timekeeper".into(), callback).is_ok() {
            awkernel_lib::interrupt::enable_irq(irq);
            log::info!("The time keeper has been initialized.");
        } else {
            log::warn!("Failed to register the timer interrupt handler of the time keeper.");
        }
    } else {
        log::warn!("No timer is available. Deadlines are evaluated only when the CPU is idle.");
    }
}

/// Idle on a single CPU (T2).
///
/// This runs the time keeper and waits for an interrupt if there is no
/// runnable task. It must be called from `run_main()` with no lock held.
pub(crate) fn idle() {
    #[cfg(not(feature = "std"))]
    {
        let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();

        timekeep();

        if has_runnable_task() {
            return;
        }

        if awkernel_lib::timer::is_timer_enabled() {
            // Interrupts are disabled, so an interrupt that becomes pending
            // after the check above wakes the CPU up.
            awkernel_lib::delay::wait_interrupt_atomic();
        } else {
            // Without a timer, poll the deadlines.
            let _irq_enable = awkernel_lib::interrupt::InterruptEnable::new();
            awkernel_lib::delay::wait_microsec(10);
        }
    }

    #[cfg(feature = "std")]
    {
        let dur = timekeep();

        if has_runnable_task() {
            return;
        }

        // `select::wait()` also handles the file descriptor events,
        // and `kick_timekeeper()` interrupts it.
        let dur = dur.unwrap_or(Duration::from_secs(1));
        awkernel_lib::select::wait(dur);
    }
}

fn has_runnable_task() -> bool {
    let cpu_id = awkernel_lib::cpu::cpu_id();

    crate::task::NUM_TASK_IN_QUEUE.load(core::sync::atomic::Ordering::Relaxed) > 0
        || super::clustered_queued_cpu_mask().contains(cpu_id)
        || (super::PREEMPTION_ENABLED && super::peek_preemption_pending(cpu_id).is_some())
}
