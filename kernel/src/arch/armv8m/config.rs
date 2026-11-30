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

// Memory sizes of the board.
//
// QEMU `mps3-an547` has 2 GiB of DDR, which holds the kernel, the stacks,
// and the heaps. A board with less memory must reduce these sizes. The
// sizes of the boot stack (the stack of the first thread, which runs the
// primary CPU's `main()`) and of the exception stack (MSP) are defined in
// the linker script (`kernel/ld/armv8m-mps3-an547.lds`).

/// The size of the backup heap, which is used when the primary heap is
/// exhausted.
pub const BACKUP_HEAP_SIZE: usize = 64 * 1024 * 1024;

/// The maximum size of the primary heap. The primary heap takes the rest of
/// the memory after the backup heap, up to this size.
pub const MAX_PRIMARY_HEAP_SIZE: usize = 512 * 1024 * 1024;

/// The size of the stack of a thread for preemption, which is allocated
/// from the heap. Every task may run on such a thread, so this should be as
/// large as the boot stack.
pub const THREAD_STACK_SIZE: usize = 2 * 1024 * 1024;
