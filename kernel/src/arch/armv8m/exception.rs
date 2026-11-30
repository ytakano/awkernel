//! Vector table, reset handler, and exception handlers of Armv8-M.
//!
//! - Threads run in Thread mode on PSP, and exception handlers run in Handler
//!   mode on MSP.
//! - Exception handlers run with PRIMASK = 1, like interrupt handlers of the
//!   other architectures, which run with interrupts disabled. The entry stubs
//!   execute `cpsid i`, and `cpsie i` right before the exception return
//!   (see plan/cortex_m55.md §3.2). An interrupt is taken only if PRIMASK is
//!   0, so returning with PRIMASK = 0 restores the state of the interrupted
//!   context.

use awkernel_lib::arch::armv8m::scb;
use core::{arch::global_asm, fmt::Write};

/// The number of external interrupts in the vector table.
const NUM_IRQ_VECTORS: usize = 480;

global_asm!(
    "
.syntax unified
.thumb

.section .vectors, \"a\"
.global __vector_table
.align 2
__vector_table:
    .word __msp_stack_top     // 0: initial MSP
    .word reset_handler       // 1: reset
    .word fault_entry         // 2: NMI
    .word fault_entry         // 3: HardFault
    .word fault_entry         // 4: MemManage
    .word fault_entry         // 5: BusFault
    .word fault_entry         // 6: UsageFault
    .word fault_entry         // 7: SecureFault
    .word 0                   // 8
    .word 0                   // 9
    .word 0                   // 10
    .word fault_entry         // 11: SVCall (not used)
    .word fault_entry         // 12: DebugMonitor
    .word 0                   // 13
    .word pendsv_entry        // 14: PendSV
    .word fault_entry         // 15: SysTick (not used)
    .rept {num_irqs}
    .word irq_entry           // 16-: external interrupts
    .endr

.section .text.reset_handler, \"ax\"
.global reset_handler
.type reset_handler, %function
.thumb_func
reset_handler:
    // Never unwound through (ARM EHABI).
    .fnstart
    .cantunwind
    cpsid   i

    // Handler stack (MSP) and its limit.
    ldr     r0, =__msp_stack_top
    msr     msp, r0
    ldr     r0, =__msp_stack_bottom
    msr     msplim, r0

    // VTOR
    ldr     r0, ={vtor}
    ldr     r1, =__vectors_start
    str     r1, [r0]

    // Enable the FPU and MVE (CP10 and CP11 full access).
    ldr     r0, ={cpacr}
    ldr     r1, [r0]
    orr     r1, r1, #(0xF << 20)
    str     r1, [r0]

    // FPCCR: ASPEN = 1, LSPEN = 0.
    //
    // For simplicity, lazy stacking is disabled for now, and FP/MVE
    // registers are saved immediately on every exception entry.
    // The optimization of enabling lazy stacking is planned. To enable it,
    // PendSV must execute an FP instruction before building the fake frame
    // so that s0-s15/FPSCR/VPR of the original frame are saved
    // (see plan/cortex_m55.md §3.2).
    ldr     r0, ={fpccr}
    ldr     r1, ={fpccr_val}
    str     r1, [r0]

    // Enable MemManage, BusFault, UsageFault, and SecureFault.
    ldr     r0, ={shcsr}
    ldr     r1, [r0]
    orr     r1, r1, #{shcsr_val}
    str     r1, [r0]

    dsb
    isb

    // Clear .bss.
    ldr     r0, =__bss_start
    ldr     r1, =__bss_end
    movs    r2, #0
1:
    cmp     r0, r1
    bhs     2f
    str     r2, [r0], #4
    b       1b
2:

    // Thread stack (PSP) and its limit.
    ldr     r0, =__boot_stack_bottom
    msr     psplim, r0
    ldr     r0, =__boot_stack_top
    msr     psp, r0

    // Thread mode uses PSP (CONTROL.SPSEL = 1), and stays privileged.
    mrs     r0, control
    orr     r0, r0, #2
    msr     control, r0
    isb

    bl      kernel_main
3:
    wfi
    b       3b
    .fnend
.size reset_handler, . - reset_handler

.section .text.exception_entry, \"ax\"

// External interrupts.
.global irq_entry
.type irq_entry, %function
.thumb_func
irq_entry:
    // Never unwound through (ARM EHABI).
    .fnstart
    .cantunwind
    cpsid   i
    push    {{r0, lr}}          // keep 8-byte alignment
    mrs     r0, ipsr
    subs    r0, r0, #16         // IRQ number
    bl      armv8m_irq_handler
    pop     {{r0, lr}}
    cpsie   i
    bx      lr
    .fnend
.size irq_entry, . - irq_entry

// Faults and unused exceptions. They never return.
.global fault_entry
.type fault_entry, %function
.thumb_func
fault_entry:
    // Never unwound through (ARM EHABI).
    .fnstart
    .cantunwind
    cpsid   i
    tst     lr, #4              // EXC_RETURN.SPSEL
    ite     eq
    mrseq   r0, msp
    mrsne   r0, psp
    mov     r1, lr
    mrs     r2, ipsr
    bl      armv8m_fault_handler
4:
    wfi
    b       4b
    .fnend
.size fault_entry, . - fault_entry
",
    num_irqs = const NUM_IRQ_VECTORS,
    vtor = const scb::VTOR,
    cpacr = const scb::CPACR,
    fpccr = const scb::FPCCR,
    fpccr_val = const scb::FPCCR_ASPEN,
    shcsr = const scb::SHCSR,
    shcsr_val = const scb::SHCSR_FAULTS_ENABLE,
);

/// Handle an external interrupt. Called by `irq_entry` with PRIMASK = 1.
#[no_mangle]
extern "C" fn armv8m_irq_handler(irq: u32) {
    let irq = irq as u16;

    if irq == super::config::PREEMPT_IRQ {
        super::preempt::request_preemption();
        return;
    }

    awkernel_lib::interrupt::handle_irq(irq);
}

/// Dump the state of a fault and stop.
#[no_mangle]
extern "C" fn armv8m_fault_handler(frame: *const u32, exc_return: u32, ipsr: u32) -> ! {
    let name = match ipsr {
        2 => "NMI",
        3 => "HardFault",
        4 => "MemManage",
        5 => "BusFault",
        6 => "UsageFault",
        7 => "SecureFault",
        11 => "SVCall",
        12 => "DebugMonitor",
        15 => "SysTick",
        _ => "unknown exception",
    };

    let (cfsr, hfsr, mmfar, bfar) = unsafe {
        (
            scb::read(scb::CFSR),
            scb::read(scb::HFSR),
            scb::read(scb::MMFAR),
            scb::read(scb::BFAR),
        )
    };

    // Do not touch the stacked frame if the stack overflowed.
    let stkof = cfsr & (1 << 20) != 0; // UFSR.STKOF
    let (pc, lr, xpsr) = if stkof || frame.is_null() {
        (0, 0, 0)
    } else {
        unsafe { (*frame.add(6), *frame.add(5), *frame.add(7)) }
    };

    let task = awkernel_async_lib::task::get_current_task(0);

    // Print directly to the console. The logger is buffered and flushed by a
    // task, which never runs again.
    let mut con = super::console::UnsafeConsole;
    let _ = write!(con, "\r\n*** {name} ***\r\n");
    let _ = write!(
        con,
        "EXC_RETURN = {exc_return:#010x}, CFSR = {cfsr:#010x}, HFSR = {hfsr:#010x}, MMFAR = {mmfar:#010x}, BFAR = {bfar:#010x}\r\n"
    );
    let _ = write!(
        con,
        "PC = {pc:#010x}, LR = {lr:#010x}, xPSR = {xpsr:#010x}, SP = {:#010x}, task = {task:?}\r\n",
        frame as usize
    );

    if hfsr & (1 << 30) != 0 {
        let _ = write!(
            con,
            "A configurable fault was escalated to HardFault (HFSR.FORCED).\r\n"
        );
    }

    if stkof {
        let _ = write!(con, "Stack overflow (UFSR.STKOF).\r\n");
    }

    awkernel_lib::delay::wait_forever();
}
