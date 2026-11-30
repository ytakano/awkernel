//! # Awkernel
//!
//! Awkernel is a safe and realtime operating system.
//! It can execute async/await applications in kernel space safely.

#![cfg_attr(feature = "x86", feature(abi_x86_interrupt))]
#![allow(unused_features)]
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

use alloc::boxed::Box;
use awkernel_async_lib::{
    scheduler::{wake_task, SchedulerType},
    task::{self, TaskResult},
};
use core::{
    fmt::Debug,
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU16, Ordering},
};
use kernel_info::KernelInfo;

mod arch;
mod config;
mod kernel_info;

#[cfg(not(feature = "std"))]
mod nostd;

pub use awkernel_macros::main;

/// Signature of the symbol defined by `#[awkernel::main]`.
pub type UserMain = fn() -> Pin<Box<dyn Future<Output = TaskResult> + Send>>;

extern "Rust" {
    fn __awkernel_user_main() -> Pin<Box<dyn Future<Output = TaskResult> + Send>>;
}

// Fails to compile if the extern declaration drifts from `UserMain`.
const _: UserMain = || unsafe { __awkernel_user_main() };

static PRIMARY_READY: AtomicBool = AtomicBool::new(false);
static NUM_READY_WORKER: AtomicU16 = AtomicU16::new(0);
#[cfg(feature = "period-index-propagation")]
const PERF_PRINT_INTERVAL_SECS: u64 = 30;

/// `main` function is called from each CPU.
/// `kernel_info.cpu_id` represents the CPU identifier.
/// The primary CPU's identifier is 0.
///
/// `Info` of `KernelInfo<Info>` represents architecture specific information.
fn main<Info: Debug>(kernel_info: KernelInfo<Info>) {
    #[cfg(feature = "perf")]
    awkernel_async_lib::task::perf::start_kernel();

    log::info!("CPU#{} is starting.", kernel_info.cpu_id);

    if kernel_info.cpu_id == 0 {
        // Primary CPU.

        #[cfg(feature = "std")]
        if make_stdin_nonblocking().is_err() {
            log::warn!("failed to make stdin non-blocking.");
        }

        unsafe { awkernel_lib::cpu::set_num_cpu(kernel_info.num_cpu) };

        init_cpu_execution_speed(kernel_info.cpu_id);

        #[cfg(not(feature = "std"))]
        init_interrupt();

        awkernel_lib::sanity::check();

        // Userland.
        task::spawn(
            "main".into(),
            unsafe { __awkernel_user_main() },
            SchedulerType::PrioritizedFIFO(31),
        );

        if kernel_info.num_cpu == 1 {
            run_single_cpu();
        }

        PRIMARY_READY.store(true, Ordering::SeqCst);

        // Wait until all other CPUs have incremented NUM_CPU
        while NUM_READY_WORKER.load(Ordering::SeqCst) < (kernel_info.num_cpu - 1) as u16 {
            awkernel_lib::delay::wait_microsec(10);
        }

        // Enable awkernel_lib::cpu::sleep_cpu() and awkernel_lib::cpu::wakeup_cpu().
        unsafe { awkernel_lib::cpu::init_sleep() };

        #[cfg(feature = "period-index-propagation")]
        let mut last_print = awkernel_lib::time::Instant::now();

        loop {
            #[cfg(feature = "period-index-propagation")]
            if last_print.elapsed().as_secs() >= PERF_PRINT_INTERVAL_SECS {
                awkernel_async_lib::task::perf::print_timestamp_table();

                last_print = awkernel_lib::time::Instant::now();
            }
            // handle IRQs
            {
                let _irq_enable = awkernel_lib::interrupt::InterruptEnable::new();
            }

            let dur = wake_task(); // Wake executable tasks periodically.

            // Wake up other CPUs if there are any tasks to run. This runs before
            // the sleep, because `wake_cpu(0)` on CPU 0 does nothing, so a task
            // that `wake_task()` enqueued gets no other notification.
            awkernel_async_lib::task::wake_workers();

            #[cfg(feature = "std")]
            {
                let dur = dur.unwrap_or(core::time::Duration::from_secs(1));
                awkernel_lib::select::wait(dur);
            }

            #[cfg(feature = "perf")]
            awkernel_async_lib::task::perf::start_idle();

            #[cfg(not(feature = "std"))]
            {
                let dur = dur.unwrap_or(core::time::Duration::from_secs(1));
                let us = dur.as_micros();

                if awkernel_lib::timer::is_timer_enabled() && us > 1000 {
                    let _int_guard = awkernel_lib::interrupt::InterruptGuard::new();
                    awkernel_lib::cpu::sleep_cpu(Some(dur));
                } else {
                    let _irq_enable = awkernel_lib::interrupt::InterruptEnable::new();
                    awkernel_lib::delay::wait_microsec(10);
                }
            }

            #[cfg(feature = "perf")]
            awkernel_async_lib::task::perf::start_kernel();
        }
    }

    // Non-primary CPUs.
    while !PRIMARY_READY.load(Ordering::SeqCst) {
        awkernel_lib::delay::wait_microsec(10);
    }

    init_cpu_execution_speed(kernel_info.cpu_id);

    #[cfg(not(feature = "std"))]
    {
        awkernel_lib::interrupt::enable_irq(config::PREEMPT_IRQ);
        awkernel_lib::interrupt::enable_irq(config::WAKEUP_IRQ);

        if let Some(irq) = awkernel_lib::timer::irq_id() {
            awkernel_lib::interrupt::enable_irq(irq);
        }
    }

    NUM_READY_WORKER.fetch_add(1, Ordering::Relaxed);

    awkernel_lib::cpu::wait_init_sleep();

    unsafe { task::run() }; // Execute tasks.
}

/// Run tasks on a single CPU.
///
/// CPU 0 is both the primary core and the only worker. Instead of the loop of
/// the primary CPU, the time keeper is driven by the timer interrupt, the idle
/// loop, and kicks (see `awkernel_async_lib::scheduler::timekeeper`).
fn run_single_cpu() -> ! {
    log::info!("Running on a single CPU.");

    #[cfg(not(feature = "std"))]
    {
        // CPU 0 receives preemption requests from itself.
        awkernel_lib::interrupt::enable_irq(config::PREEMPT_IRQ);
    }

    // Enable awkernel_lib::cpu::sleep_cpu() and awkernel_lib::cpu::wakeup_cpu().
    unsafe { awkernel_lib::cpu::init_sleep() };

    #[cfg(not(feature = "std"))]
    unsafe {
        awkernel_async_lib::scheduler::timekeeper::init()
    };

    // There is no loop of the primary CPU, so a task prints the table.
    #[cfg(feature = "period-index-propagation")]
    task::spawn(
        "perf timestamp table".into(),
        print_timestamp_table_periodically(),
        SchedulerType::PrioritizedFIFO(31),
    );

    unsafe { task::run() }; // Execute tasks.

    unreachable!("task::run() never returns");
}

/// Print the timestamp table of perf periodically.
#[cfg(feature = "period-index-propagation")]
async fn print_timestamp_table_periodically() -> task::TaskResult {
    loop {
        awkernel_async_lib::sleep(core::time::Duration::from_secs(PERF_PRINT_INTERVAL_SECS)).await;
        awkernel_async_lib::task::perf::print_timestamp_table();
    }
}

#[cfg(feature = "std")]
fn make_stdin_nonblocking() -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    let stdin = std::io::stdin();
    let fd = stdin.as_raw_fd();

    awkernel_lib::file_control::set_nonblocking(fd)
}

#[cfg(not(feature = "std"))]
fn init_interrupt() {
    awkernel_lib::interrupt::set_preempt_irq(
        config::PREEMPT_IRQ,
        awkernel_async_lib::task::preemption,
        awkernel_async_lib::task::voluntary_preemption,
    );

    // IRQ for wakeup CPUs.
    awkernel_lib::interrupt::set_wakeup_irq(config::WAKEUP_IRQ);
    awkernel_lib::interrupt::enable_irq(config::WAKEUP_IRQ);
}

#[cfg_attr(any(not(feature = "dvfs"), feature = "std"), allow(unused_variables))]
fn init_cpu_execution_speed(cpu_id: usize) {
    #[cfg(all(feature = "dvfs", not(feature = "std")))]
    match unsafe { awkernel_lib::dvfs::cpu_init(cpu_id) } {
        Ok(_) => log::info!("CPU#{cpu_id} Successfully initialized DVFS"),
        Err(e) => log::warn!("CPU#{cpu_id} Failed to initialize DVFS: {e:?}"),
    }
}
