//! Entry point of the kernel on Arm MPS3 AN547.
//!
//! `reset_handler` calls `kernel_main()` in Thread mode on PSP with PRIMASK = 1.

use super::{config::*, console};
use crate::{config::BACKUP_HEAP_SIZE, kernel_info::KernelInfo};
use alloc::boxed::Box;
use awkernel_lib::{
    arch::armv8m::{nvic::Nvic, sse_timer},
    heap,
};

extern "C" {
    static __heap_start: u8;
    static __heap_end: u8;
}

#[no_mangle]
pub unsafe extern "C" fn kernel_main() -> ! {
    unsafe { crate::config::init() };

    // Early console.
    console::init_port(UART0_BASE, UART_CLOCK);
    awkernel_lib::console::unsafe_puts(
        "\r\nAwkernel is booting on Cortex-M55 (MPS3 AN547)\r\n\r\n",
    );

    // Heap.
    let heap_start = &raw const __heap_start as usize;
    let heap_end = &raw const __heap_end as usize;
    assert!(heap_start + BACKUP_HEAP_SIZE < heap_end);

    let backup_start = heap_start;
    let backup_size = BACKUP_HEAP_SIZE;
    let primary_start = backup_start + backup_size;
    let primary_size = (heap_end - primary_start).min(MAX_PRIMARY_HEAP_SIZE);

    heap::init_primary(primary_start, primary_size);
    heap::init_backup(backup_start, backup_size);
    heap::TALLOC.use_primary_then_backup();

    // Console and logger.
    console::init(UART0_BASE, UART0_RX_IRQ);

    log::info!(
        "Primary heap: start = {primary_start:#x}, size = {}MiB",
        primary_size >> 20
    );
    log::info!(
        "Backup heap: start = {backup_start:#x}, size = {}MiB",
        backup_size >> 20
    );

    // Time source.
    sse_timer::init(
        SYSCOUNTER_CONTROL_BASE,
        SYSTIMER0_BASE,
        SYSCOUNTER_FREQUENCY,
    );

    // Interrupt controller.
    let nvic = Nvic::new();
    log::info!("NVIC: {} IRQs", nvic.num_irqs());
    assert!(PREEMPT_IRQ < nvic.num_irqs() && WAKEUP_IRQ < nvic.num_irqs());
    awkernel_lib::interrupt::register_interrupt_controller(Box::new(nvic));

    // One-shot timer.
    awkernel_lib::timer::register_timer(Box::new(sse_timer::SseTimer::new(
        SYSTIMER0_BASE,
        SYSTIMER0_IRQ,
    )));

    let kernel_info = KernelInfo {
        info: (),
        cpu_id: 0,
        num_cpu: 1,
    };

    crate::main(kernel_info);

    unreachable!();
}
