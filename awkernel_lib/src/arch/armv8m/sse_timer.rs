//! System counter and system timers of Arm SSE-300 (Corstone-300).
//!
//! The system counter is a 64-bit free-running counter. A system timer frame
//! reads the counter (`CNTPCT`) and raises a level-triggered interrupt when
//! the counter reaches the compare value (`CNTP_CVAL`).
//!
//! One timer frame is used both as the time source of [`crate::delay`] and
//! as the one-shot timer of [`crate::timer`].

use crate::timer::Timer;
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{AtomicU32, AtomicUsize, Ordering},
    time::Duration,
};

// System counter control frame (CNTControlBase).
const CNTCR: usize = 0x000;
const CNTCR_EN: u32 = 1;

// System timer frame (CNTBase).
const CNTPCT_LO: usize = 0x000;
const CNTPCT_HI: usize = 0x004;
const CNTP_CVAL_LO: usize = 0x020;
const CNTP_CVAL_HI: usize = 0x024;
const CNTP_CTL: usize = 0x02C;
const CNTP_CTL_ENABLE: u32 = 1;

static TIMER_BASE: AtomicUsize = AtomicUsize::new(0);
static FREQUENCY: AtomicU32 = AtomicU32::new(0);

/// Enable the system counter and use the timer frame at `timer_base` as the
/// time source. `frequency` is the frequency of the system counter in Hz.
///
/// # Safety
///
/// `control_base` and `timer_base` must be the addresses of the system
/// counter control frame and a system timer frame, and this must be called
/// once during kernel initialization.
pub unsafe fn init(control_base: usize, timer_base: usize, frequency: u32) {
    let cntcr = (control_base + CNTCR) as *mut u32;
    write_volatile(cntcr, read_volatile(cntcr) | CNTCR_EN);

    // Disable the interrupt of the timer.
    write_volatile((timer_base + CNTP_CTL) as *mut u32, 0);

    FREQUENCY.store(frequency, Ordering::Relaxed);
    TIMER_BASE.store(timer_base, Ordering::Release);
}

/// The frequency of the system counter in Hz.
#[inline(always)]
pub fn frequency() -> u32 {
    FREQUENCY.load(Ordering::Relaxed)
}

/// Read the system counter. Returns 0 before [`init`].
#[inline]
pub fn counter() -> u64 {
    let base = TIMER_BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }

    read_counter(base)
}

#[inline]
fn read_counter(base: usize) -> u64 {
    // Read the upper word twice to detect a carry from the lower word.
    unsafe {
        loop {
            let hi = read_volatile((base + CNTPCT_HI) as *const u32);
            let lo = read_volatile((base + CNTPCT_LO) as *const u32);
            let hi2 = read_volatile((base + CNTPCT_HI) as *const u32);
            if hi == hi2 {
                return ((hi as u64) << 32) | lo as u64;
            }
        }
    }
}

/// Convert counts of the system counter to nanoseconds.
#[inline]
pub fn counts_to_nanos(counts: u64) -> u128 {
    let freq = frequency() as u128;
    if freq == 0 {
        return 0;
    }
    counts as u128 * 1_000_000_000 / freq
}

/// A one-shot timer using a system timer frame.
pub struct SseTimer {
    base: usize,
    irq: u16,
}

impl SseTimer {
    /// # Safety
    ///
    /// `base` must be the address of a system timer frame whose interrupt is `irq`.
    pub const unsafe fn new(base: usize, irq: u16) -> Self {
        Self { base, irq }
    }
}

impl Timer for SseTimer {
    fn reset(&self, dur: Duration) {
        let freq = frequency() as u128;
        let counts = (dur.as_nanos() * freq / 1_000_000_000).max(1);
        let cval = read_counter(self.base).saturating_add(counts.min(u64::MAX as u128) as u64);

        unsafe {
            // Disable the timer while updating the 64-bit compare value.
            write_volatile((self.base + CNTP_CTL) as *mut u32, 0);
            write_volatile((self.base + CNTP_CVAL_LO) as *mut u32, cval as u32);
            write_volatile((self.base + CNTP_CVAL_HI) as *mut u32, (cval >> 32) as u32);
            write_volatile((self.base + CNTP_CTL) as *mut u32, CNTP_CTL_ENABLE);
        }
    }

    fn irq_id(&self) -> u16 {
        self.irq
    }

    fn disable(&self) {
        // The interrupt is level-triggered, and disabling the timer deasserts it.
        unsafe { write_volatile((self.base + CNTP_CTL) as *mut u32, 0) };
    }
}
