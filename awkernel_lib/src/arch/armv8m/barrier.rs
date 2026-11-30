use super::ArmV8M;
use crate::barrier::Barrier;
use core::arch::asm;

impl Barrier for ArmV8M {
    #[inline(always)]
    fn membar_enter() {
        unsafe { asm!("dmb sy") };
    }

    #[inline(always)]
    fn membar_exit() {
        unsafe { asm!("dmb sy") };
    }

    #[inline(always)]
    fn membar_producer() {
        unsafe { asm!("dmb st") };
    }

    #[inline(always)]
    fn membar_consumer() {
        unsafe { asm!("dmb sy") };
    }

    #[inline(always)]
    fn membar_sync() {
        unsafe { asm!("dmb sy") };
    }

    #[inline(always)]
    fn bus_space_barrier(_flags: u32) {
        unsafe { asm!("dsb sy") };
    }
}
