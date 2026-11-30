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
//!
//! # Suppressing Kicks on a Single CPU
//!
//! A kick costs an interrupt and a run of [`timekeep()`], and most kicks
//! find nothing to do (e.g. every enqueue of a channel message kicks).
//! So, on a single CPU, the time keeper records when the one-shot timer
//! fires, and a kick is issued only if the timer would fire too late:
//!
//! - A new sleep deadline kicks only if it is earlier than the timer
//!   ([`kick_timekeeper_by()`]).
//! - An enqueue kicks only if a PrioritizedRR task is running, and the timer
//!   does not fire by the end of its time quantum
//!   ([`kick_timekeeper_on_enqueue()`]). The run queues affect the time keeper
//!   only through the time quantum, which matters only while a PrioritizedRR
//!   task is running.
//! - A PrioritizedRR task dispatched by `run_main()` runs the time keeper only
//!   if a task is queued and the timer does not fire by the end of its time
//!   quantum ([`arm_time_quantum()`]).
//!
//! The timer may fire earlier than necessary; [`timekeep()`] then re-arms it.
//! The invariant is that the timer fires no later than the earliest sleep
//! deadline and, while a PrioritizedRR task is running and a task is queued,
//! the end of its time quantum. A pending kick counts as a timer that fires
//! now.
//!
//! With two or more CPUs, every kick wakes the primary CPU up as before.
//!
//! The time keeper on a single CPU, including the suppression of kicks, is
//! verified by a SPIN model in
//! `specification/awkernel_async_lib/src/scheduler/timekeeper_single_cpu`.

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

/// Deadlines on a single CPU, in microseconds of `uptime()`.
///
/// They are accessed only by CPU 0 with interrupts disabled, so they need no
/// lock. 64-bit atomics are not available on 32-bit targets, so a deadline
/// is stored in 32 bits and compared by wrapping arithmetic. A deadline
/// further than [`MAX_TRACKED_US`](deadline::MAX_TRACKED_US) is not tracked,
/// which is always safe: an untracked timer never suppresses a kick.
#[cfg(not(feature = "std"))]
mod deadline {
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use core::time::Duration;

    /// Deadlines further than this from now are not tracked (about 17 min.).
    pub(super) const MAX_TRACKED_US: u64 = 1 << 30;

    /// `true` if the one-shot timer is set, or a kick is pending.
    static TIMER_SET: AtomicBool = AtomicBool::new(false);

    /// When the one-shot timer fires (no earlier than the actual time).
    static TIMER_AT: AtomicU32 = AtomicU32::new(0);

    /// `true` if a PrioritizedRR task was dispatched last.
    static QUANTUM_SET: AtomicBool = AtomicBool::new(false);

    /// When the time quantum of the PrioritizedRR task dispatched last ends.
    static QUANTUM_END: AtomicU32 = AtomicU32::new(0);

    #[inline(always)]
    pub(super) fn now_us() -> u64 {
        awkernel_lib::delay::uptime()
    }

    #[inline(always)]
    fn duration_us_ceil(dur: Duration) -> u64 {
        let ns = dur.as_nanos();
        ns.div_ceil(1000).min(u64::MAX as u128) as u64
    }

    /// Record that the timer fires after `dur` from now, or is disabled.
    ///
    /// This must be called after the timer is set up, so that the recorded
    /// time is no earlier than the actual one.
    pub(super) fn set_timer(dur: Option<Duration>) {
        match dur {
            Some(dur) => {
                let dur = duration_us_ceil(dur);
                if dur < MAX_TRACKED_US {
                    TIMER_AT.store(now_us().wrapping_add(dur) as u32, Ordering::Relaxed);
                    TIMER_SET.store(true, Ordering::Relaxed);
                } else {
                    TIMER_SET.store(false, Ordering::Relaxed);
                }
            }
            None => TIMER_SET.store(false, Ordering::Relaxed),
        }
    }

    /// Record that a kick is pending, which runs the time keeper now.
    pub(super) fn set_kick_pending() {
        TIMER_AT.store(now_us() as u32, Ordering::Relaxed);
        TIMER_SET.store(true, Ordering::Relaxed);
    }

    /// Return `true` if the timer fires no later than `t`.
    pub(super) fn timer_fires_by(t: u64) -> bool {
        if !TIMER_SET.load(Ordering::Relaxed) {
            return false;
        }

        let now = now_us();
        if t > now && t - now >= MAX_TRACKED_US {
            // The timer is tracked, so it fires earlier than `t`.
            return true;
        }

        // Both are within about 2^30 us from now.
        let diff = (t as u32).wrapping_sub(TIMER_AT.load(Ordering::Relaxed)) as i32;
        diff >= 0
    }

    /// Record the start of the time quantum of a PrioritizedRR task, or that
    /// a task of another scheduler is dispatched (`quantum` is `None`).
    pub(super) fn set_quantum(start_us: u64, quantum: Option<Duration>) {
        match quantum {
            Some(q) => {
                // Truncating the end is safe: it only makes kicks more likely.
                let end = start_us.saturating_add(q.as_micros() as u64);
                QUANTUM_END.store(end as u32, Ordering::Relaxed);
                QUANTUM_SET.store(true, Ordering::Relaxed);
            }
            None => QUANTUM_SET.store(false, Ordering::Relaxed),
        }
    }

    /// Return the end of the time quantum of the running PrioritizedRR task.
    ///
    /// This may return the end of a task that is no longer running, which is
    /// safe: it only makes kicks more likely.
    pub(super) fn quantum_end() -> Option<u64> {
        if !QUANTUM_SET.load(Ordering::Relaxed) {
            return None;
        }

        // Restore the upper bits from now. The quantum ends within
        // 2^31 us from now.
        let now = now_us();
        let diff = QUANTUM_END.load(Ordering::Relaxed).wrapping_sub(now as u32) as i32;
        Some(now.wrapping_add_signed(diff as i64))
    }
}

/// Make the time keeper re-evaluate the deadlines.
///
/// This must be called after registering a new deadline or enqueuing a task,
/// unless [`kick_timekeeper_by()`] or [`kick_timekeeper_on_enqueue()`] is
/// used. It never runs the time keeper inline, so it can be called with any
/// lock held and in an interrupt handler.
#[inline]
pub(crate) fn kick_timekeeper() {
    #[cfg(not(feature = "std"))]
    if awkernel_lib::cpu::is_single_cpu() {
        kick_single_cpu(None);
        return;
    }

    // With two or more CPUs, wake the primary CPU up.
    // On `std`, this notifies `select::wait()` of CPU 0, which is the idle
    // wait of CPU 0 also on a single CPU.
    awkernel_lib::cpu::wake_cpu(0);
}

/// Make the time keeper re-evaluate the deadlines after registering a sleep
/// deadline `deadline`.
///
/// On a single CPU, this does nothing if the timer fires by `deadline`.
#[inline]
pub(crate) fn kick_timekeeper_by(deadline: awkernel_lib::time::Instant) {
    #[cfg(not(feature = "std"))]
    if awkernel_lib::cpu::is_single_cpu() {
        // Truncating is safe: an earlier deadline only makes a kick more likely.
        kick_single_cpu(Some(deadline.uptime().as_micros() as u64));
        return;
    }

    let _ = deadline;
    kick_timekeeper();
}

/// Make the time keeper re-evaluate the deadlines after enqueuing a task.
///
/// On a single CPU, the run queues affect the time keeper only through the
/// time quantum of a running PrioritizedRR task, so this kicks only if such
/// a task may be running and the timer does not fire by the end of its time
/// quantum.
#[inline]
pub(crate) fn kick_timekeeper_on_enqueue() {
    #[cfg(not(feature = "std"))]
    if awkernel_lib::cpu::is_single_cpu() {
        let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();
        if let Some(end) = deadline::quantum_end() {
            kick_single_cpu(Some(end));
        }
        return;
    }

    kick_timekeeper();
}

/// Kick the time keeper on a single CPU, unless the timer fires by `by`.
#[cfg(not(feature = "std"))]
fn kick_single_cpu(by: Option<u64>) {
    let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();

    if IN_TIMEKEEP.load(Ordering::Relaxed) {
        // `timekeep()` evaluates the deadlines again before it returns.
        KICKED.store(true, Ordering::Relaxed);
        return;
    }

    if let Some(by) = by {
        if deadline::timer_fires_by(by) {
            return;
        }
    }

    // Defer `timekeep()` to the wakeup IRQ handler.
    deadline::set_kick_pending();
    let irq = awkernel_lib::interrupt::get_wakeup_irq();
    awkernel_lib::interrupt::send_ipi(irq, awkernel_lib::cpu::cpu_id() as u32);
}

/// Record that a task is dispatched on CPU 0 at `start`, which is the start
/// of its time quantum if it is a PrioritizedRR task (`quantum` is `Some`).
///
/// This is called by `TaskInfo::update_last_executed()`. It does nothing
/// with two or more CPUs.
#[inline]
pub(crate) fn note_dispatch(start: awkernel_lib::time::Instant, quantum: Option<Duration>) {
    #[cfg(not(feature = "std"))]
    if awkernel_lib::cpu::is_single_cpu() {
        let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();
        deadline::set_quantum(start.uptime().as_micros() as u64, quantum);
    }

    #[cfg(feature = "std")]
    let _ = (start, quantum);
}

/// On a single CPU, arm the time quantum of a PrioritizedRR task dispatched
/// by `run_main()`.
///
/// This runs the time keeper only if another task is queued and the timer
/// does not fire by the end of the time quantum. If no task is queued, the
/// next enqueue kicks the time keeper.
///
/// This must be called after `update_last_executed()` of the task, with no
/// lock of the scheduler held.
pub(crate) fn arm_time_quantum() {
    #[cfg(not(feature = "std"))]
    {
        if crate::task::NUM_TASK_IN_QUEUE.load(core::sync::atomic::Ordering::Relaxed) == 0 {
            return;
        }

        let covered = {
            let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();
            matches!(deadline::quantum_end(), Some(end) if deadline::timer_fires_by(end))
        };

        if !covered {
            timekeep();
        }
    }

    #[cfg(feature = "std")]
    timekeep();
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
    /// Leave the time keeper even if `wake_task()` panics (a handler of a
    /// sleeping task may panic). Then the next deadline is unknown, so the
    /// timer is set up to run the time keeper again soon.
    struct TimekeepGuard {
        completed: bool,
    }

    impl Drop for TimekeepGuard {
        fn drop(&mut self) {
            IN_TIMEKEEP.store(false, Ordering::Relaxed);

            if self.completed {
                return;
            }

            if awkernel_lib::timer::is_timer_enabled() {
                awkernel_lib::timer::reset(MIN_TIMER_DURATION);
                deadline::set_timer(Some(MIN_TIMER_DURATION));
            } else {
                deadline::set_timer(None);
            }
        }
    }

    let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();

    IN_TIMEKEEP.store(true, Ordering::Relaxed);
    let mut guard = TimekeepGuard { completed: false };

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

    guard.completed = true;
    drop(guard); // IN_TIMEKEEP = false

    if awkernel_lib::timer::is_timer_enabled() {
        match dur {
            Some(d) => {
                let d = d.max(MIN_TIMER_DURATION);
                awkernel_lib::timer::reset(d);
                deadline::set_timer(Some(d));
            }
            None => {
                awkernel_lib::timer::disable();
                deadline::set_timer(None);
            }
        }
    } else {
        // Without a timer, the deadlines are polled. Never suppress kicks.
        deadline::set_timer(None);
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
