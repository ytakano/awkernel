//! Preemption on Armv8-M by a Thread-mode trampoline (method A of
//! plan/cortex_m55.md §3.2).
//!
//! On Cortex-M, being in an exception is a state of the core, not a frame on
//! the stack. So, a thread must not be switched in Handler mode, or the
//! switched thread runs in Handler mode and blocks the interrupts of the same
//! or lower priority. Instead, a preemption request returns from the
//! exception into a trampoline in Thread mode, which calls `preemption()`.
//! The switch is then the usual function-call style `context_switch` between
//! threads, the same as on the other architectures.
//!
//! 1. The PREEMPT_IRQ handler sets [`PREEMPT_REQUEST`] and pends PendSV,
//!    only if a task is running.
//! 2. PendSV (the lowest priority, so it runs right before returning to
//!    Thread mode) pushes the EXC_RETURN of the interrupted thread and a fake
//!    basic exception frame whose PC is `preempt_trampoline` on PSP, and
//!    returns to the trampoline with PRIMASK = 1.
//! 3. `preempt_trampoline` calls `preemption()`, which may switch to another
//!    thread. When this thread is resumed, the trampoline sets
//!    [`RETURN_PENDING`], pends PendSV, and enables interrupts.
//! 4. PendSV discards its own frame, pops the saved EXC_RETURN, and returns
//!    to the original frame of the interrupted thread. If a new preemption
//!    has been requested meanwhile, it builds a fake frame again (step 2):
//!    there is only one pending bit of PendSV, so the return and the request
//!    may be merged into one PendSV.
//!
//! This protocol is verified by a SPIN model in
//! `specification/kernel/src/arch/armv8m/preempt`.
//!
//! Lazy FP stacking is disabled (FPCCR.LSPEN = 0), so the FP context of the
//! original frame is saved when the exception is taken. For simplicity, lazy
//! stacking is disabled for now, and FP/MVE registers are saved immediately
//! on every exception entry. The optimization of enabling lazy stacking is
//! planned. To enable it, PendSV must execute an FP instruction before
//! building the fake frame so that s0-s15/FPSCR/VPR of the original frame
//! are saved (see plan/cortex_m55.md §3.2).

use awkernel_lib::arch::armv8m::scb;
use core::{
    arch::global_asm,
    sync::atomic::{AtomicBool, Ordering},
};

/// A preemption is requested.
static PREEMPT_REQUEST: AtomicBool = AtomicBool::new(false);

/// The trampoline finished `preemption()` and waits for PendSV to return to
/// the original frame.
static RETURN_PENDING: AtomicBool = AtomicBool::new(false);

/// EXC_RETURN.SPSEL: the frame is on PSP.
const EXC_RETURN_SPSEL: u32 = 1 << 2;
/// EXC_RETURN.Mode: returns to Thread mode.
const EXC_RETURN_MODE: u32 = 1 << 3;
/// EXC_RETURN.FType: 1 if the frame is a basic frame (no FP context).
const EXC_RETURN_FTYPE: u32 = 1 << 4;

/// Size of a basic exception frame (r0-r3, r12, lr, pc, xPSR).
const BASIC_FRAME_SIZE: u32 = 8 * 4;
/// Size of an extended exception frame (+ s0-s15, FPSCR, VPR).
const EXTENDED_FRAME_SIZE: u32 = 26 * 4;
/// xPSR bit 9: the frame has a padding word for 8-byte alignment.
const XPSR_PADDING: u32 = 1 << 9;
/// xPSR.T (Thumb)
const XPSR_THUMB: u32 = 1 << 24;

/// Request a preemption on this CPU.
/// This is called by the PREEMPT_IRQ handler with PRIMASK = 1.
pub fn request_preemption() {
    if awkernel_async_lib::task::get_current_task(0).is_some() {
        PREEMPT_REQUEST.store(true, Ordering::Relaxed);
        scb::set_pendsv();
    }
}

/// The result of `armv8m_pendsv`, read by `pendsv_entry`.
#[repr(C)]
struct PendSvResult {
    psp: u32,
    exc_return: u32,
    /// PRIMASK after the exception return.
    primask: u32,
    _pad: u32,
}

/// The body of PendSV. See the module documentation.
///
/// # Safety
///
/// This must be called only by `pendsv_entry` with PRIMASK = 1.
#[no_mangle]
unsafe extern "C" fn armv8m_pendsv(psp: u32, exc_return: u32, result: *mut PendSvResult) {
    let mut psp = psp;
    let mut exc_return = exc_return;

    if RETURN_PENDING.swap(false, Ordering::Relaxed) {
        // Discard the frame of this PendSV, which is pushed in the trampoline.
        let xpsr = *((psp + 7 * 4) as *const u32);
        psp += frame_size(exc_return, xpsr);

        // Pop the EXC_RETURN of the original frame (and the padding word).
        exc_return = *(psp as *const u32);
        psp += 8;
    }

    let is_thread =
        exc_return & (EXC_RETURN_MODE | EXC_RETURN_SPSEL) == (EXC_RETURN_MODE | EXC_RETURN_SPSEL);

    let primask = if PREEMPT_REQUEST.swap(false, Ordering::Relaxed)
        && is_thread
        && awkernel_async_lib::task::get_current_task(0).is_some()
    {
        // The pushes below are memory writes and `msr psp`, which PSPLIM
        // does not check. So, check the stack limit here.
        if psp.wrapping_sub(8 + BASIC_FRAME_SIZE) < psplim() {
            stack_overflow(psp);
        }

        // Push the EXC_RETURN of the original frame and a padding word.
        // PSP is 8-byte aligned after an exception entry, and stays aligned.
        psp -= 8;
        *(psp as *mut u32) = exc_return;
        *((psp + 4) as *mut u32) = 0;

        // Push a fake basic frame to return to the trampoline.
        psp -= BASIC_FRAME_SIZE;
        let frame = psp as *mut u32;
        for i in 0..5 {
            *frame.add(i) = 0; // r0-r3, r12
        }
        *frame.add(5) = 0xFFFF_FFFF; // lr: the trampoline never returns
        *frame.add(6) = (preempt_trampoline as *const () as usize as u32) & !1; // pc
        *frame.add(7) = XPSR_THUMB; // xPSR (no padding)

        // Return to the fake basic frame. Reuse the other bits of the
        // EXC_RETURN given by the hardware (e.g. ES and S in the Secure state).
        exc_return |= EXC_RETURN_FTYPE;

        // The trampoline runs with interrupts disabled.
        1
    } else {
        0
    };

    let result = &mut *result;
    result.psp = psp;
    result.exc_return = exc_return;
    result.primask = primask;
}

/// Read PSPLIM.
#[inline(always)]
fn psplim() -> u32 {
    let psplim: u32;
    unsafe {
        core::arch::asm!("mrs {}, psplim", out(reg) psplim, options(nomem, nostack, preserves_flags))
    };
    psplim
}

/// A thread has no room for the fake frame. Stop the system like a stack
/// overflow detected by PSPLIM (UFSR.STKOF).
fn stack_overflow(psp: u32) -> ! {
    use core::fmt::Write;

    let task = awkernel_async_lib::task::get_current_task(0);
    let _ = write!(
        super::console::UnsafeConsole,
        "\r\n*** PendSV ***\r\nStack overflow while preempting: PSP = {psp:#010x}, PSPLIM = {:#010x}, task = {task:?}\r\n",
        psplim()
    );

    awkernel_lib::delay::wait_forever();
}

/// The size of the exception frame of `exc_return` and `xpsr`.
fn frame_size(exc_return: u32, xpsr: u32) -> u32 {
    let size = if exc_return & EXC_RETURN_FTYPE == 0 {
        EXTENDED_FRAME_SIZE
    } else {
        BASIC_FRAME_SIZE
    };

    if xpsr & XPSR_PADDING != 0 {
        size + 4
    } else {
        size
    }
}

/// Called by `preempt_trampoline` in Thread mode with PRIMASK = 1.
#[no_mangle]
extern "C" fn armv8m_preempt_trampoline() {
    awkernel_lib::interrupt::handle_preemption();

    // Return to the original frame by PendSV after `cpsie i`.
    RETURN_PENDING.store(true, Ordering::Relaxed);
    scb::set_pendsv();
}

extern "C" {
    fn preempt_trampoline() -> !;
}

global_asm!(
    "
.syntax unified
.thumb
.section .text.exception_entry, \"ax\"

.global pendsv_entry
.type pendsv_entry, %function
.thumb_func
pendsv_entry:
    // Never unwound through (ARM EHABI).
    .fnstart
    .cantunwind
    cpsid   i
    push    {{r4, lr}}
    sub     sp, sp, #16         // PendSvResult
    mrs     r0, psp
    mov     r1, lr
    mov     r2, sp
    bl      armv8m_pendsv
    ldr     r0, [sp, #0]        // psp
    ldr     r1, [sp, #4]        // exc_return
    ldr     r2, [sp, #8]        // primask
    add     sp, sp, #16
    pop     {{r4, lr}}
    msr     psp, r0
    mov     lr, r1
    cbnz    r2, 1f
    cpsie   i
1:
    bx      lr
    .fnend
.size pendsv_entry, . - pendsv_entry

// Thread mode, PRIMASK = 1, and SP points to the saved EXC_RETURN.
.global preempt_trampoline
.type preempt_trampoline, %function
.thumb_func
preempt_trampoline:
    // Never unwound through (ARM EHABI).
    .fnstart
    .cantunwind
    bl      armv8m_preempt_trampoline
    // SP points to the saved EXC_RETURN again. PendSV is taken right
    // after interrupts are enabled, and returns to the original frame.
    cpsie   i
2:
    b       2b
    .fnend
.size preempt_trampoline, . - preempt_trampoline
"
);
