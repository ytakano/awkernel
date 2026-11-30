use super::{sse_timer, ArmV8M};
use crate::delay::Delay;

impl Delay for ArmV8M {
    #[inline(always)]
    fn wait_interrupt() {
        unsafe { core::arch::asm!("wfi") };
    }

    fn wait_microsec(usec: u64) {
        let freq = sse_timer::frequency() as u64;
        if freq == 0 {
            // The time source is not initialized yet.
            for _ in 0..usec * 10 {
                core::hint::spin_loop();
            }
            return;
        }

        let start = sse_timer::counter();
        let counts = usec.saturating_mul(freq) / 1_000_000;
        while sse_timer::counter().wrapping_sub(start) < counts {
            core::hint::spin_loop();
        }
    }

    fn uptime() -> u64 {
        (sse_timer::counts_to_nanos(sse_timer::counter()) / 1_000) as u64
    }

    fn uptime_nano() -> u128 {
        sse_timer::counts_to_nanos(sse_timer::counter())
    }

    fn cpu_counter() -> u64 {
        sse_timer::counter()
    }
}
