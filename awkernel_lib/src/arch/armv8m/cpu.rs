use super::ArmV8M;
use crate::cpu::CPU;

// Awkernel supports only a single core on Armv8-M.
const _: () = assert!(
    crate::cpu::NUM_MAX_CPU <= 8,
    "set AWKERNEL_NUM_MAX_CPU (e.g. 1) for Armv8-M; per-CPU arrays of 512 CPUs do not fit in SRAM"
);

impl CPU for ArmV8M {
    #[inline(always)]
    fn cpu_id() -> usize {
        0
    }

    #[inline(always)]
    fn raw_cpu_id() -> usize {
        0
    }
}
