//! Verify that the time quantum of PrioritizedRR is armed when a task is
//! dispatched without being enqueued.
//!
//! Scenario (plan/cortex_m55.md §3.1.1):
//! 1. A PrioritizedFIFO task (the controller) is running.
//! 2. The controller spawns PrioritizedRR tasks. They are enqueued while a
//!    FIFO task is running, so no time quantum is armed.
//! 3. The controller blocks (sleeps). An RR task is dispatched from the run
//!    queue without being enqueued.
//! 4. The RR tasks never yield. They must still be rotated by the time
//!    quantum.
//!
//! On a single CPU, the time keeper is tickless, so if the quantum is not
//! armed at the dispatch point, the first RR task runs until the controller
//! wakes up, and the other RR tasks never run in the meantime.
//!
//! The RR tasks count how many times they are preempted, by detecting gaps
//! in their busy loops, and record when they run for the first time.

#![no_std]

use awkernel_async_lib::{scheduler::SchedulerType, sleep, spawn};
use awkernel_lib::{
    cpu::{first_worker, num_cpu},
    delay::uptime,
};
use core::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

/// The time the controller sleeps, during which the RR tasks run.
const MEASURE_MS: u64 = 1000;

/// The time quantum of PrioritizedRR.
const RR_QUANTUM_MS: u64 = 4;

/// A gap in a busy loop longer than this is a preemption.
const GAP_US: u64 = 1000;

/// The maximum number of RR tasks.
const MAX_TASKS: usize = 8;

static STOP: AtomicBool = AtomicBool::new(false);
static NUM_PREEMPTED: AtomicUsize = AtomicUsize::new(0);
/// `uptime()` in microseconds truncated to `usize` (wrapping on 32-bit
/// targets), when each RR task runs for the first time. 0 means never.
static FIRST_RUN: [AtomicUsize; MAX_TASKS] = [const { AtomicUsize::new(0) }; MAX_TASKS];

pub async fn run() {
    sleep(Duration::from_secs(1)).await;

    spawn(
        "rr_dispatch_controller".into(),
        controller(),
        SchedulerType::PrioritizedFIFO(0),
    )
    .await;
}

async fn controller() {
    log::info!("test_rr_dispatch_quantum: start");

    // More RR tasks than workers, so that the RR tasks must be rotated.
    let num_workers = num_cpu() - first_worker(num_cpu());
    let num_tasks = (num_workers + 1).min(MAX_TASKS);

    let start = uptime();

    for id in 0..num_tasks {
        spawn(
            "rr_dispatch_busy".into(),
            busy(id),
            SchedulerType::PrioritizedRR(0),
        )
        .await;
    }

    // Block, so that an RR task is dispatched without being enqueued.
    sleep(Duration::from_millis(MEASURE_MS)).await;

    STOP.store(true, Ordering::Relaxed);

    let preempted = NUM_PREEMPTED.load(Ordering::Relaxed);

    // Every RR task must have run soon after the controller blocked.
    // The bound is loose for slow emulators, but much shorter than the
    // measurement time, which is how long an RR task would wait without the
    // quantum.
    let bound = MEASURE_MS * 1000 / 4;
    let mut all_started = true;
    for (id, first) in FIRST_RUN.iter().enumerate().take(num_tasks) {
        let first = first.load(Ordering::Relaxed);
        if first == 0 {
            log::error!("test_rr_dispatch_quantum: task {id} never ran");
            all_started = false;
        } else {
            let delay = first.wrapping_sub(start as usize) as u64;
            log::info!("test_rr_dispatch_quantum: task {id} first ran after {delay} [us]");
            if delay > bound {
                all_started = false;
            }
        }
    }

    // There is one RR task more than the workers, so it takes over a worker
    // once per quantum (4 ms), and the RR tasks are preempted about
    // `MEASURE_MS / 4` times regardless of the number of workers.
    // Without the quantum armed at the dispatch point, they are preempted
    // only when other timers (e.g. sleeping services) happen to evaluate the
    // quantum, which was about a quarter of the expected count on QEMU
    // `mps3-an547`. Require half of the expected count.
    let min_preempted = (MEASURE_MS / RR_QUANTUM_MS) as usize / 2;

    log::info!(
        "test_rr_dispatch_quantum: {num_tasks} tasks on {num_workers} workers, preempted {preempted} times in {MEASURE_MS} [ms]"
    );

    if all_started && preempted >= min_preempted {
        log::info!("test_rr_dispatch_quantum: [OK]");
    } else {
        log::error!("test_rr_dispatch_quantum: [FAIL]");
    }
}

async fn busy(id: usize) {
    let now = (uptime() as usize).max(1);
    let _ = FIRST_RUN[id].compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);

    let mut prev = uptime();
    while !STOP.load(Ordering::Relaxed) {
        let now = uptime();
        if now.saturating_sub(prev) > GAP_US {
            NUM_PREEMPTED.fetch_add(1, Ordering::Relaxed);
        }
        prev = now;
    }
}
