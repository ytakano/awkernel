# Armv8-M (Cortex-M55)

Awkernel runs on Armv8-M Mainline (Cortex-M55) of Arm MPS3 AN547
(Corstone-300) on QEMU `mps3-an547`.

| Feature | Board |
|---------|-------|
| `armv8m` | the architecture |
| `mps3_an547` | the board (implies `armv8m`) |

```text
$ make armv8m RELEASE=1
$ make qemu-mps3-an547 RELEASE=1
$ scripts/qemu_smoke_armv8m.sh   # smoke tests on QEMU
```

It runs on a [single CPU](single_cpu.md) in the Secure state, without an MMU
or an MPU. Panics are unwound by ARM EHABI (see [Panic](#panic)).

## Memory Map and Boot

The linker script is
[kernel/ld/armv8m-mps3-an547.lds](https://github.com/tier4/awkernel/blob/main/kernel/ld/armv8m-mps3-an547.lds).

| Region | Address | Contents |
|--------|---------|----------|
| ITCM | `0x0000_0000` | The vector table. |
| DDR | `0x6000_0000` | The kernel, the stacks, and the heaps. |
| Peripherals | `0x4xxx_xxxx` | The Non-secure aliases of the UART and the system timer. |

In the Secure state with the SAU disabled, every address is Secure, so the
MPCs and PPCs need no configuration. The kernel and the peripherals are
placed at Non-secure addresses, so that they need not move when Awkernel
runs in the Non-secure state in the future.

The reset handler (`kernel/src/arch/armv8m/exception.rs`) sets MSP and
MSPLIM, VTOR, enables the FPU and MVE, disables lazy FP stacking, enables
the configurable fault handlers, clears `.bss`, sets PSP and PSPLIM to the
boot stack, switches Thread mode to PSP, and calls `kernel_main()`.
Exceptions use MSP (Handler mode), and threads use PSP (Thread mode).

The memory sizes of a board are defined in
`kernel/src/arch/armv8m/config.rs` (`BACKUP_HEAP_SIZE`,
`MAX_PRIMARY_HEAP_SIZE`, and `THREAD_STACK_SIZE`) and in the linker script
(the boot stack and the exception stack).

## Devices

| Device | Driver | IRQ |
|--------|--------|-----|
| NVIC | `awkernel_lib/src/arch/armv8m/nvic.rs` | |
| CMSDK APB UART0 | `kernel/src/arch/armv8m/console.rs` | 34 (RX) |
| SSE-300 system counter and system timer 0 | `awkernel_lib/src/arch/armv8m/sse_timer.rs` | 3 |

The system counter (32 MHz) is the time source (`uptime()`), and the compare
value of the system timer 0 is the one-shot timer of the time keeper.

The preemption IRQ (126) and the wakeup IRQ (127) are not connected to any
device. The CPU pends them on itself by NVIC STIR, which is how
`send_ipi()` is implemented.

## Interrupts

Cortex-M does not set PRIMASK when it takes an exception. Awkernel disables
interrupts in every interrupt handler, like the other architectures: the
entry stub executes `cpsid i`, and the exit stub `cpsie i` (PRIMASK is not
restored by the exception return). Otherwise, releasing a lock in an
interrupt handler would call `voluntary_preemption()` in Handler mode.

All external IRQs have the same priority, so they do not nest. PendSV has
the lowest priority.

While PRIMASK = 1, a BusFault, a UsageFault, or a MemManage fault is
escalated to a HardFault. The HardFault handler reads CFSR to show the
original fault.

## Preemption

On Cortex-M, being in an exception is a state of the core, not a frame on
the stack. If an interrupt handler switched to another thread, the thread
would run in Handler mode, and the interrupts of the same or lower priority
would be blocked. So, Awkernel returns from the exception into a trampoline
in Thread mode, which calls `preemption()`. The thread switch itself is the
same function-call style `context_switch` as on the other architectures.

The implementation is
[kernel/src/arch/armv8m/preempt.rs](https://github.com/tier4/awkernel/blob/main/kernel/src/arch/armv8m/preempt.rs).

1. The preemption IRQ handler sets `PREEMPT_REQUEST` and pends PendSV, only
   if a task is running.
2. PendSV pushes the EXC_RETURN of the interrupted thread (with a padding
   word, to keep 8-byte alignment) and a fake basic exception frame, whose
   PC is `preempt_trampoline`, on PSP, and returns to the fake frame with
   PRIMASK = 1.
3. `preempt_trampoline` calls `preemption()`, which may switch to another
   thread. When the thread is resumed, the trampoline sets `RETURN_PENDING`,
   pends PendSV, and enables interrupts.
4. PendSV discards its own frame, pops the saved EXC_RETURN, and returns to
   the original frame of the interrupted thread. If a preemption has been
   requested meanwhile, it builds a fake frame again (step 2): there is
   only one pending bit of PendSV, so the return and the request may be
   merged into one PendSV.

```text
 Thread A (PSP)                          Handler (MSP)
 ------------------------------------    ---------------------------------
 task code  -- IRQ -------------------->  preemption IRQ: request, pend PendSV
            <-- tail-chain ------------   PendSV: push EXC_RETURN, fake frame
 preempt_trampoline (PRIMASK = 1)
   preemption() -> context_switch -> other threads ...
   ... resumed
   RETURN_PENDING, pend PendSV, cpsie --> PendSV: discard own frame,
                                          pop EXC_RETURN
 task code  <-- exception return ------   (the original frame)
```

The EXC_RETURN values are not hard-coded. The value given by the hardware
is saved and reused, and only FType is set to 1 (a basic frame) to return to
the fake frame.

The protocol is verified by a SPIN model in
[specification/kernel/src/arch/armv8m/preempt](https://github.com/tier4/awkernel/tree/main/specification/kernel/src/arch/armv8m/preempt).

### Floating-Point Registers

- Lazy stacking is disabled (`FPCCR.LSPEN = 0`), so s0-s15, FPSCR, and VPR
  of the interrupted thread are saved in the extended exception frame when
  the exception is taken. To enable lazy stacking, PendSV must execute an
  FP instruction before building the fake frame.
- `context_switch` always saves s16-s31, regardless of CONTROL.FPCA,
  because returning to the fake basic frame clears FPCA while s16-s31 of
  the interrupted thread are still live.
- FPSCR is not saved by `context_switch`. Its mode bits and cumulative
  flags are shared by all threads.

[test_fp_preemption](https://github.com/tier4/awkernel/tree/main/applications/tests/test_fp_preemption)
checks that floating-point registers are preserved across preemptions.

### Stack Overflow

There is no MMU or MPU to guard the stacks. Instead, the stack limit
registers detect stack overflows.

- MSPLIM is set by the reset handler.
- PSPLIM is switched by `context_switch` with the stack pointer:
  `Context::set_stack_limit()` sets the bottom of the stack of a thread.
- PendSV checks the stack limit by itself before it pushes the fake frame,
  because memory writes and `msr psp` are not checked by PSPLIM.

A stack overflow raises a UsageFault (`UFSR.STKOF`) and stops the system
with the ID of the running task.

## Panic

32-bit Arm targets have only the unwind tables of ARM EHABI (`.ARM.exidx`
and `.ARM.extab`), not `.eh_frame` of DWARF, so the `unwinding` crate used by
the other architectures does not work. The
[ehabi_unwind](https://github.com/tier4/awkernel/tree/main/ehabi_unwind)
crate is an unwinder for ARM EHABI in pure Rust, with the same API as the
`unwinding` crate.

- `_Unwind_RaiseException` (phase 1: search, phase 2: cleanup),
  `_Unwind_Resume`, and `_Unwind_Backtrace`. The entries in assembly save
  the registers of the caller (r0-r15 and d0-d15) as the virtual register
  set.
- The personality routines of the compact model
  (`__aeabi_unwind_cpp_pr0`, `pr1`, and `pr2`), and `rust_eh_personality` of
  the generic model, which parses the LSDA of LLVM. On ARM EHABI, a
  personality routine unwinds its frame by itself.
- `begin_panic()` and `catch_unwind()`.

The decoders of the unwind instructions, the exception index table, and the
LSDA are tested on the host (`cargo test --package ehabi_unwind`).

The assembly functions that must not be unwound through (the reset handler,
the exception entries, `context_switch`, the thread entry, and the PendSV
trampoline) are marked by `.fnstart`, `.cantunwind`, and `.fnend`. Unwinding
and backtraces stop there.

The panic strategy is chosen by `PANIC` of the Makefile (`unwind` by
default, or `abort`), which is passed to `-C panic`. The code selects the
implementation by `cfg(panic = "unwind")`. With `abort`, the unwind tables
are not emitted, and a panic prints its message and stops the system. The
size of `.text`, `.rodata`, `.ARM.extab`, and `.ARM.exidx` grows by about
28% with `unwind`.

[test_panic_unwind](https://github.com/tier4/awkernel/tree/main/applications/tests/test_panic_unwind)
checks the drops of the frames, the callee-saved FP registers, and the
panics in a task, in an interrupt handler, and in a task that has been
preempted.

