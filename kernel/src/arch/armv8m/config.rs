//! Configuration of Arm MPS3 AN547 (Cortex-M55, Corstone-300).
//!
//! Peripherals are accessed through the Non-secure aliases (0x4xxx_xxxx),
//! except the system counter control frame, which exists only in the Secure
//! address space. While the core runs in the Secure state with the SAU
//! disabled, every address is Secure (see plan/cortex_m55.md §3.6).

/// IRQ for preemption requests. The CPU pends it on itself with NVIC STIR.
/// It is not connected to any device.
pub const PREEMPT_IRQ: u16 = 126;

/// IRQ for kicking the time keeper. The CPU pends it on itself with NVIC STIR.
/// It is not connected to any device.
pub const WAKEUP_IRQ: u16 = 127;

/// CMSDK APB UART0.
pub const UART0_BASE: usize = 0x4930_3000;

/// The RX interrupt of UART0.
pub const UART0_RX_IRQ: u16 = 34;

/// The frequency of the clock of the UARTs (Hz).
pub const UART_CLOCK: u32 = 25_000_000;

/// System counter control frame (Secure only).
pub const SYSCOUNTER_CONTROL_BASE: usize = 0x5810_0000;

/// System timer 0.
pub const SYSTIMER0_BASE: usize = 0x4800_0000;

/// IRQ of the system timer 0.
pub const SYSTIMER0_IRQ: u16 = 3;

/// The frequency of the system counter (Hz).
pub const SYSCOUNTER_FREQUENCY: u32 = 32_000_000;

/// The maximum size of the primary heap.
pub const MAX_PRIMARY_HEAP_SIZE: usize = 512 * 1024 * 1024;
