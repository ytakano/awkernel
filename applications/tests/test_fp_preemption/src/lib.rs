//! Verify that floating-point (and SIMD) registers are preserved across
//! preemptions.
//!
//! Tasks of the same PrioritizedRR priority run floating-point loops without
//! yielding, so they are rotated by preemption in the middle of the loops.
//! Each loop accumulates integers multiplied by a per-task scale in many
//! accumulators, whose exact results are known. If a preemption corrupts a
//! floating-point register, the result differs.

#![no_std]

use awkernel_async_lib::{scheduler::SchedulerType, spawn};
use awkernel_lib::{cpu::num_cpu, delay::wait_millisec};
use core::hint::black_box;

const NUM_ACC: usize = 16;
const NUM_ITER: u32 = 200_000;
const NUM_ROUNDS: u32 = 10;

pub async fn run() {
    wait_millisec(1000);
    log::info!("test_fp_preemption: start");

    // More tasks than workers, so that the tasks are preempted.
    for task in 0..num_cpu().max(2) * 2 {
        spawn(
            "fp_preemption".into(),
            async move {
                for round in 0..NUM_ROUNDS {
                    if fp_loop(task as u32 + 1) {
                        log::info!("test_fp_preemption: task {task} round {round} [OK]");
                    } else {
                        log::error!("test_fp_preemption: task {task} round {round} [FAIL]");
                    }
                }
            },
            SchedulerType::PrioritizedRR(1),
        )
        .await;
    }
}

/// Return `true` if the results are correct.
#[inline(never)]
fn fp_loop(scale: u32) -> bool {
    // Keep the f32 sums below 2^24, so that they are exact.
    let scale32 = scale % 4 + 1;

    let mut acc64 = [0.0f64; NUM_ACC];
    let mut acc32 = [0.0f32; NUM_ACC];
    let s64 = black_box(scale as f64);
    let s32 = black_box(scale32 as f32);

    for i in 0..black_box(NUM_ITER) {
        let x64 = (i & 0xff) as f64;
        let x32 = (i & 0xf) as f32;
        for (k, (a64, a32)) in acc64.iter_mut().zip(acc32.iter_mut()).enumerate() {
            *a64 += x64 * s64 + k as f64;
            *a32 += x32 * s32 + k as f32;
        }
    }

    // All the partial sums are integers below 2^53 (f64) and 2^24 (f32),
    // so the results are exact.
    let n = NUM_ITER as u64;
    let sum64: u64 = (0..n).map(|i| i & 0xff).sum();
    let sum32: u64 = (0..n).map(|i| i & 0xf).sum();

    acc64
        .iter()
        .zip(acc32.iter())
        .enumerate()
        .all(|(k, (a64, a32))| {
            let k = k as u64;
            let expected64 = (sum64 * scale as u64 + k * n) as f64;
            let expected32 = (sum32 * scale32 as u64 + k * n) as f32;
            *a64 == expected64 && *a32 == expected32
        })
}
