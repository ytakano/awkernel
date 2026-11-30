//! System Control Block (SCB) and other system registers of Armv8-M.

use core::ptr::{read_volatile, write_volatile};

/// Interrupt Control and State Register.
pub const ICSR: usize = 0xE000_ED04;
/// Vector Table Offset Register.
pub const VTOR: usize = 0xE000_ED08;
/// Application Interrupt and Reset Control Register.
pub const AIRCR: usize = 0xE000_ED0C;
/// Configuration and Control Register.
pub const CCR: usize = 0xE000_ED14;
/// System Handler Priority Register 3 (PendSV and SysTick).
pub const SHPR3: usize = 0xE000_ED20;
/// System Handler Control and State Register.
pub const SHCSR: usize = 0xE000_ED24;
/// Configurable Fault Status Register.
pub const CFSR: usize = 0xE000_ED28;
/// HardFault Status Register.
pub const HFSR: usize = 0xE000_ED2C;
/// MemManage Fault Address Register.
pub const MMFAR: usize = 0xE000_ED34;
/// BusFault Address Register.
pub const BFAR: usize = 0xE000_ED38;
/// Coprocessor Access Control Register.
pub const CPACR: usize = 0xE000_ED88;
/// Non-secure Access Control Register.
pub const NSACR: usize = 0xE000_ED8C;
/// Floating-point Context Control Register.
pub const FPCCR: usize = 0xE000_EF34;

/// ICSR.PENDSVSET
pub const ICSR_PENDSVSET: u32 = 1 << 28;

/// SHCSR: enable MemManage, BusFault, UsageFault, and SecureFault.
pub const SHCSR_FAULTS_ENABLE: u32 = (1 << 16) | (1 << 17) | (1 << 18) | (1 << 19);

/// FPCCR.ASPEN (automatic FP state preservation)
pub const FPCCR_ASPEN: u32 = 1 << 31;
/// FPCCR.LSPEN (lazy FP state preservation)
pub const FPCCR_LSPEN: u32 = 1 << 30;

/// # Safety
///
/// `addr` must be the address of a system register.
#[inline(always)]
pub unsafe fn read(addr: usize) -> u32 {
    read_volatile(addr as *const u32)
}

/// # Safety
///
/// `addr` must be the address of a system register, and writing `val` must be valid.
#[inline(always)]
pub unsafe fn write(addr: usize, val: u32) {
    write_volatile(addr as *mut u32, val);
}

/// Pend PendSV.
#[inline(always)]
pub fn set_pendsv() {
    unsafe { write(ICSR, ICSR_PENDSVSET) };
    dsb_isb();
}

#[inline(always)]
pub fn dsb_isb() {
    unsafe { core::arch::asm!("dsb sy", "isb sy", options(nostack, preserves_flags)) };
}

/// Request a system reset.
pub fn system_reset() -> ! {
    unsafe {
        core::arch::asm!("dsb sy");
        // VECTKEY = 0x05FA, SYSRESETREQ = bit 2
        let prigroup = read(AIRCR) & (0b111 << 8);
        write(AIRCR, (0x05FA << 16) | prigroup | (1 << 2));
        core::arch::asm!("dsb sy");
    }

    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
