//! Armv8-M Mainline (Cortex-M33/M55/M85).
//!
//! Awkernel runs on a single core in the Secure state without an MMU.
//! Threads (tasks) run in Thread mode on the process stack (PSP), and
//! exception handlers run in Handler mode on the main stack (MSP).

pub(super) mod barrier;
pub(super) mod cpu;
pub(super) mod delay;
pub(super) mod dvfs;
pub(super) mod interrupt;
pub(super) mod paging;
pub(super) mod power;

pub mod nvic;
pub mod scb;
pub mod sse_timer;

pub struct ArmV8M;

impl super::Arch for ArmV8M {}

/// Read the IPSR (the number of the active exception, or 0 in Thread mode).
#[inline(always)]
pub fn ipsr() -> u32 {
    let ipsr: u32;
    unsafe {
        core::arch::asm!("mrs {}, ipsr", out(reg) ipsr, options(nomem, nostack, preserves_flags))
    };
    ipsr
}
