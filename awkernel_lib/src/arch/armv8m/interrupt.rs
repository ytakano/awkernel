use super::ArmV8M;
use crate::interrupt::Interrupt;
use core::arch::asm;

/// Interrupts are disabled by PRIMASK.
///
/// Exception handlers run with PRIMASK = 1 (the entry stubs execute
/// `cpsid i`), like the other architectures, where interrupts are disabled
/// in interrupt handlers.
impl Interrupt for ArmV8M {
    /// Return PRIMASK (1 if interrupts are disabled).
    #[inline(always)]
    fn get_flag() -> usize {
        let primask: usize;
        unsafe {
            asm!("mrs {}, primask", out(reg) primask, options(nomem, nostack, preserves_flags))
        };
        primask & 1
    }

    #[inline(always)]
    fn disable() {
        unsafe { asm!("cpsid i", options(nomem, nostack, preserves_flags)) };
    }

    #[inline(always)]
    fn enable() {
        unsafe { asm!("cpsie i", options(nomem, nostack, preserves_flags)) };
    }

    /// Interrupts are enabled only in Thread mode with PRIMASK = 0.
    /// In Handler mode, this always returns `false`, so that the release of
    /// a lock never invokes a preemption in an exception handler.
    #[inline(always)]
    fn are_enabled() -> bool {
        Self::get_flag() == 0 && super::ipsr() == 0
    }

    #[inline(always)]
    fn set_flag(flag: usize) {
        if flag & 1 == 0 {
            Self::enable();
        } else {
            Self::disable();
        }
    }
}
