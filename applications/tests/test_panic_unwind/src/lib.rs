//! Verify that panics are unwound and caught.
//!
//! 1. `catch_unwind` runs the drops of all the frames (cleanups and
//!    `_Unwind_Resume`), and returns the payload.
//! 2. The callee-saved floating-point registers are restored at the
//!    landing pad, and a task that catches a panic by itself is not
//!    regarded as panicked.
//! 3. A panic in a task makes only the task panicked.
//! 4. A panic in an interrupt handler is caught by the interrupt dispatcher.
//! 5. A panic in a task that has been preempted (running on another thread)
//!    is caught.
//!
//! The panics print error logs and backtraces, which are expected.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use awkernel_async_lib::{
    scheduler::SchedulerType,
    sleep,
    task::{self, TaskResult},
};
use awkernel_lib::{delay::uptime, unwind::catch_unwind};
use core::{
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

/// The number of drops.
static DROPPED: AtomicUsize = AtomicUsize::new(0);

struct Guard(usize);

impl Drop for Guard {
    fn drop(&mut self) {
        DROPPED.fetch_add(self.0, Ordering::Relaxed);
    }
}

fn result(name: &str, ok: bool) {
    if ok {
        log::info!("test_panic_unwind: {name} [OK]");
    } else {
        log::error!("test_panic_unwind: {name} [FAIL]");
    }
}

pub async fn run() {
    sleep(Duration::from_secs(1)).await;
    log::info!("test_panic_unwind: start");

    test_drops();
    test_fp_registers();
    test_caught_in_task();
    test_task_panic().await;
    test_irq_panic().await;
    test_preempted_task_panic().await;

    log::info!("test_panic_unwind: done");
}

#[inline(never)]
fn level3(n: usize) -> usize {
    let _g = Guard(100);
    if black_box(n) > 0 {
        panic!("test_panic_unwind: expected panic");
    }
    n
}

#[inline(never)]
fn level2(n: usize) -> usize {
    let _g = Guard(10);
    level3(n) + 1
}

#[inline(never)]
fn level1(n: usize) -> usize {
    let _g = Guard(1);
    level2(n) + 1
}

/// 1. Drops of all the frames run.
fn test_drops() {
    DROPPED.store(0, Ordering::Relaxed);

    let r = catch_unwind(|| level1(1));
    let dropped = DROPPED.load(Ordering::Relaxed);
    result("drops", r.is_err() && dropped == 111);

    // No panic.
    let r = catch_unwind(|| level1(0));
    result("no panic", matches!(r, Ok(2)));

    // Nested catch_unwind.
    let r = catch_unwind(|| {
        let inner = catch_unwind(|| level1(1));
        inner.is_err()
    });
    result("nested", matches!(r, Ok(true)));
}

/// 2. The callee-saved FP registers (d8-d15) are restored.
fn test_fp_registers() {
    let a = black_box(1.5f64);
    let b = black_box(2.25f64);
    let c = black_box(-3.125f64);
    let d = black_box(4.0625f64);

    // The values are live across the call, so they are likely kept in
    // callee-saved registers. `fp_panic` clobbers d8-d15 before panicking.
    let r = catch_unwind(|| fp_panic(black_box(7.0)));

    let sum = a + b + c + d;
    result("fp registers", r.is_err() && sum == 4.6875);
}

#[inline(never)]
fn fp_panic(x: f64) -> f64 {
    let mut acc = [x; 8];
    for i in 0..black_box(64) {
        for (k, v) in acc.iter_mut().enumerate() {
            *v = *v * 1.0001 + (i * k) as f64;
        }
    }
    if black_box(true) {
        panic!("test_panic_unwind: expected panic with FP registers");
    }
    acc.iter().sum()
}

/// Wait until `cond` holds, up to 2 seconds.
///
/// A panicked task is scheduled by the panicked scheduler, whose priority
/// is the lowest. So, its unwinding may be delayed by the other tasks.
async fn wait_until(cond: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        if cond() {
            return true;
        }
        sleep(Duration::from_millis(10)).await;
    }
    cond()
}

/// Return `true` if the task has panicked: a panicked task is removed (the
/// tasks of this test never finish otherwise), or is still marked as
/// panicked.
fn is_panicked(task_id: u32) -> bool {
    task::get_task(task_id).is_none_or(|task| {
        let mut node = awkernel_lib::sync::mutex::MCSNode::new();
        let info = task.info.lock(&mut node);
        info.panicked()
    })
}

/// A task that catches a panic by itself is not regarded as panicked, and
/// keeps its scheduler type.
fn test_caught_in_task() {
    let Some(me) = task::get_current_task(awkernel_lib::cpu::cpu_id()) else {
        result("caught in task", false);
        return;
    };

    let ok = task::get_task(me).is_some_and(|task| {
        let mut node = awkernel_lib::sync::mutex::MCSNode::new();
        let info = task.info.lock(&mut node);
        !info.panicked() && !matches!(info.get_scheduler_type(), SchedulerType::Panicked)
    });
    result("caught in task", ok);
}

/// 3. A panic in a task.
async fn test_task_panic() {
    DROPPED.store(0, Ordering::Relaxed);

    let task_id = task::spawn(
        "panic_task".into(),
        async {
            sleep(Duration::from_millis(10)).await;
            level1(1);
            TaskResult::Ok(())
        },
        SchedulerType::PrioritizedFIFO(1),
    );

    // The values in the future of the task are not dropped by unwinding, so
    // only the drops of the frames are counted.
    let ok = wait_until(|| is_panicked(task_id) && DROPPED.load(Ordering::Relaxed) == 111).await;
    result("task", ok);
}

const TEST_IRQ: u16 = 120;
static IRQ_CALLED: AtomicBool = AtomicBool::new(false);

/// 4. A panic in an interrupt handler.
///
/// The IRQ is raised by `send_ipi()` to the CPU itself, which works for any
/// IRQ only on Armv8-M (NVIC STIR). On the GIC, an IPI must be an SGI.
async fn test_irq_panic() {
    if !cfg!(target_arch = "arm") {
        log::info!("test_panic_unwind: irq (skipped)");
        return;
    }

    if awkernel_lib::interrupt::register_handler(
        TEST_IRQ,
        "test_panic_unwind".into(),
        Box::new(|_irq| {
            IRQ_CALLED.store(true, Ordering::Relaxed);
            let _g = Guard(1);
            level1(1);
        }),
    )
    .is_err()
    {
        result("irq (register)", false);
        return;
    }

    DROPPED.store(0, Ordering::Relaxed);
    awkernel_lib::interrupt::enable_irq(TEST_IRQ);
    awkernel_lib::interrupt::send_ipi(TEST_IRQ, awkernel_lib::cpu::cpu_id() as u32);

    sleep(Duration::from_millis(10)).await;

    let called = IRQ_CALLED.load(Ordering::Relaxed);
    let dropped = DROPPED.load(Ordering::Relaxed);
    result("irq", called && dropped == 112);

    awkernel_lib::interrupt::disable_irq(TEST_IRQ);
}

static PREEMPTED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// 5. A panic in a task after it has been preempted.
async fn test_preempted_task_panic() {
    DROPPED.store(0, Ordering::Relaxed);
    STOP.store(false, Ordering::Relaxed);

    // Busy tasks that rotate with the panicking task, one per worker CPU.
    // They never yield, so this task must preempt them to stop them.
    let num_workers = awkernel_lib::cpu::num_cpu()
        - awkernel_lib::cpu::first_worker(awkernel_lib::cpu::num_cpu());
    for _ in 0..num_workers {
        task::spawn(
            "busy".into(),
            async {
                while !STOP.load(Ordering::Relaxed) {
                    core::hint::spin_loop();
                }
                TaskResult::Ok(())
            },
            SchedulerType::PrioritizedRR(0),
        );
    }

    let task_id = task::spawn(
        "preempted_panic".into(),
        async {
            // Spin until preempted at least once.
            let mut prev = uptime();
            let start = prev;
            while uptime() - start < 1_000_000 {
                let now = uptime();
                if now - prev > 1000 {
                    PREEMPTED.store(true, Ordering::Relaxed);
                    break;
                }
                prev = now;
            }

            level1(1);
            TaskResult::Ok(())
        },
        SchedulerType::PrioritizedRR(0),
    );

    // The RR tasks rotate, and this task wakes up by a higher priority.
    sleep(Duration::from_millis(1500)).await;
    STOP.store(true, Ordering::Relaxed);

    let ok = wait_until(|| is_panicked(task_id) && DROPPED.load(Ordering::Relaxed) == 111).await;
    let preempted = PREEMPTED.load(Ordering::Relaxed);
    result("preempted task", preempted && ok);
}
