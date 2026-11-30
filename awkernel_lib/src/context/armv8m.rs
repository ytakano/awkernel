//! Context switch of Armv8-M.
//!
//! `context_switch` is a function-call style switch between threads in
//! Thread mode, like the other architectures. It saves and restores only the
//! callee-saved registers (AAPCS): r4-r11, sp, lr, and s16-s31.
//!
//! - s16-s31 are always saved, regardless of CONTROL.FPCA. A thread that was
//!   preempted by an exception may have live s16-s31 even if FPCA is 0
//!   (see plan/cortex_m55.md §3.2).
//! - FPSCR is not saved. Its mode bits and cumulative exception flags are
//!   shared by all threads, as the AArch64 implementation does not save FPCR.
use core::arch::global_asm;

#[derive(Debug, Copy, Clone, Default)]
#[repr(C)]
pub struct Context {
    /// r4-r11
    pub gp_regs: [u32; 8],

    /// Stack pointer (PSP).
    pub sp: u32,

    /// Link register (return address with the Thumb bit).
    pub lr: u32,

    /// s16-s31
    pub fp_regs: [u32; 16],
}

global_asm!(
    "
.syntax unified
.thumb
.global context_switch
.type context_switch, %function
.thumb_func
context_switch:
    // r0: current, r1: next

    // Save the current context.
    stmia   r0!, {{r4-r11}}
    mov     r2, sp
    str     r2, [r0], #4
    str     lr, [r0], #4
    vstmia  r0!, {{s16-s31}}

    // Restore the next context.
    ldmia   r1!, {{r4-r11}}
    ldr     r2, [r1], #4
    ldr     lr, [r1], #4
    vldmia  r1!, {{s16-s31}}
    mov     sp, r2

    // The exclusive monitor may be held by the previous thread.
    clrex

    bx      lr
.size context_switch, . - context_switch
"
);

impl crate::context::Context for Context {
    unsafe fn set_stack_pointer(&mut self, sp: usize) {
        // AAPCS requires 8-byte alignment at public interfaces.
        self.sp = (sp & !7) as u32;
    }

    unsafe fn set_entry_point(&mut self, entry: extern "C" fn(usize) -> !, arg: usize) {
        self.gp_regs[0] = arg as u32; // r4
        self.gp_regs[1] = entry as usize as u32; // r5
        self.lr = entry_point as *const () as usize as u32;
    }

    unsafe fn set_argument(&mut self, arg: usize) {
        self.gp_regs[0] = arg as u32; // r4
    }
}

extern "C" {
    fn entry_point() -> !;
}

global_asm!(
    "
.syntax unified
.thumb
.global entry_point
.type entry_point, %function
.thumb_func
entry_point:
    mov     r0, r4
    blx     r5
1:
    wfi
    b       1b
.size entry_point, . - entry_point
"
);
