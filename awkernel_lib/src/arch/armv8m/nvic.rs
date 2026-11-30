//! Nested Vectored Interrupt Controller (NVIC) of Armv8-M.
//!
//! IRQ numbers are the numbers of the external interrupts,
//! i.e. the exception number minus 16.

use super::scb;
use crate::interrupt::InterruptController;
use alloc::boxed::Box;

/// Interrupt Set-Enable Registers.
const ISER: usize = 0xE000_E100;
/// Interrupt Clear-Enable Registers.
const ICER: usize = 0xE000_E180;
/// Interrupt Set-Pending Registers.
const ISPR: usize = 0xE000_E200;
/// Interrupt Clear-Pending Registers.
const ICPR: usize = 0xE000_E280;
/// Interrupt Priority Registers (one byte per IRQ).
const IPR: usize = 0xE000_E400;
/// Software Trigger Interrupt Register.
const STIR: usize = 0xE000_EF00;
/// Interrupt Controller Type Register.
const ICTR: usize = 0xE000_E004;

/// The priority of all the external interrupts.
///
/// All the external interrupts have the same priority, so that an interrupt
/// handler is never interrupted by another interrupt, even between the entry
/// stub and `cpsid i`.
pub const IRQ_PRIORITY: u8 = 0x80;

/// The priority of PendSV (the lowest).
pub const PENDSV_PRIORITY: u8 = 0xFF;

pub struct Nvic {
    num_irqs: u16,
}

impl Nvic {
    /// Initialize the NVIC. All the interrupts are disabled and the
    /// priorities of all the interrupts are set to [`IRQ_PRIORITY`].
    ///
    /// # Safety
    ///
    /// This must be called once during kernel initialization.
    pub unsafe fn new() -> Self {
        // ICTR.INTLINESNUM: the number of interrupt lines in units of 32.
        let lines = ((scb::read(ICTR) & 0xF) + 1) * 32;
        let num_irqs = lines.min(480) as u16;

        for i in 0..(num_irqs as usize / 32) {
            scb::write(ICER + i * 4, !0);
            scb::write(ICPR + i * 4, !0);
        }

        for irq in 0..num_irqs as usize {
            core::ptr::write_volatile((IPR + irq) as *mut u8, IRQ_PRIORITY);
        }

        // PendSV has the lowest priority, so that it is tail-chained after
        // all the other exceptions.
        let shpr3 = scb::read(scb::SHPR3) & !(0xFF << 16);
        scb::write(scb::SHPR3, shpr3 | ((PENDSV_PRIORITY as u32) << 16));

        scb::dsb_isb();

        Self { num_irqs }
    }

    pub fn num_irqs(&self) -> u16 {
        self.num_irqs
    }

    /// Return `true` if `irq` is pending.
    pub fn is_pending(&self, irq: u16) -> bool {
        let reg = ISPR + (irq as usize / 32) * 4;
        unsafe { scb::read(reg) & (1 << (irq % 32)) != 0 }
    }
}

impl InterruptController for Nvic {
    fn enable_irq(&mut self, irq: u16) {
        if irq >= self.num_irqs {
            log::warn!("NVIC: IRQ #{irq} is out of range.");
            return;
        }

        unsafe { scb::write(ISER + (irq as usize / 32) * 4, 1 << (irq % 32)) };
        scb::dsb_isb();
    }

    fn disable_irq(&mut self, irq: u16) {
        if irq >= self.num_irqs {
            return;
        }

        unsafe { scb::write(ICER + (irq as usize / 32) * 4, 1 << (irq % 32)) };
        scb::dsb_isb();
    }

    /// Cortex-M dispatches each interrupt to its own vector,
    /// so the pending interrupts are not collected.
    fn pending_irqs(&self) -> Box<dyn Iterator<Item = u16>> {
        Box::new(core::iter::empty())
    }

    /// Pend `irq` on the CPU itself. There is only a single CPU.
    fn send_ipi(&mut self, irq: u16, _cpu_id: u32) {
        unsafe { scb::write(STIR, irq as u32) };
        scb::dsb_isb();
    }

    fn send_ipi_broadcast(&mut self, irq: u16) {
        self.send_ipi(irq, 0);
    }

    fn send_ipi_broadcast_without_self(&mut self, _irq: u16) {}

    fn irq_range(&self) -> (u16, u16) {
        (0, self.num_irqs)
    }

    fn irq_range_for_pnp(&self) -> (u16, u16) {
        (0, 0)
    }
}
