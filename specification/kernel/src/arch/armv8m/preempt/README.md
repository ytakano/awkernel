# Preemption on Armv8-M (PendSV Trampoline)

On Cortex-M, being in an exception is a state of the core, not a frame on
the stack, so a thread must not be switched in Handler mode.
Awkernel returns from the exception into a trampoline in Thread mode, which
calls `preemption()`. The switch is then the usual function-call style
`context_switch` between threads, the same as on the other architectures
(see the TLA+ models of [AArch64](../../../../../awkernel_lib/src/context/aarch64/)
and [x86_64](../../../../../awkernel_lib/src/context/x86/)).

1. The PREEMPT IRQ handler sets `PREEMPT_REQUEST` and pends PendSV.
2. PendSV pushes the EXC_RETURN of the interrupted thread and a fake basic
   frame whose PC is the trampoline, and returns to it with PRIMASK = 1.
3. The trampoline calls `preemption()`, which may switch to another thread.
   When the thread is resumed, the trampoline sets `RETURN_PENDING`, pends
   PendSV, and enables interrupts.
4. PendSV discards its own frame, pops the saved EXC_RETURN, and returns to
   the original frame. If a preemption has been requested meanwhile, it
   builds a fake frame again: there is only one pending bit of PendSV, so
   the return and the request may be merged into one PendSV.

This is a SPIN model of the protocol, which manipulates the exception frames
on the thread stacks.

## Target

- [kernel/src/arch/armv8m/preempt.rs](../../../../../../kernel/src/arch/armv8m/preempt.rs)

## Model

- Two threads. Thread 0 runs a task. Thread 1 has been preempted, and is in
  `preemption()` called by the trampoline. `preemption()` returns or switches
  to the other thread.
- A stack is a sequence of the original frame, the saved EXC_RETURN, the
  fake frame, and the exception frame of the trampoline. Each frame of an
  exception taken from Thread mode is a basic or an extended (FP) frame.
- An IRQ may be taken whenever PRIMASK = 0 in Thread mode, and in PendSV
  before `cpsid i` (nesting). An IRQ may or may not request a preemption.
  `NUM_IRQ` bounds the number of IRQs.
- PendSV is taken when it is pending and PRIMASK = 0, and is tail-chained
  after an exception that returns with PRIMASK = 0. PRIMASK is not restored
  by the exception return.

## Subjects to be Verified

1. When a thread returns to the task, its original frame is restored (the
   stack is balanced), PRIMASK = 0, and no preemption request is lost (a
   request is pending with PendSV).
2. PendSV discards its own frame of the right size (basic or extended), and
   pops the saved EXC_RETURN.
3. The trampoline starts with PRIMASK = 1, and never spins forever.
4. The stacks are bounded.

To confirm that the model detects violations, bugs can be injected:

| Definition | Bug |
|------------|-----|
| `BUG_DROP_REQUEST` | PendSV does not handle a request after a return. |
| `BUG_BASIC_FRAME_ONLY` | PendSV discards its own frame as a basic frame. |
| `BUG_NO_RETURN_PENDING` | The trampoline does not set `RETURN_PENDING`. |

## Run

```text
$ ./run.sh
```

## Result

```text
OK: expected verified, got verified (errors: 0, states: 33) DEFS="-DNUM_IRQ=1"
OK: expected verified, got verified (errors: 0, states: 119) DEFS="-DNUM_IRQ=2"
OK: expected verified, got verified (errors: 0, states: 247) DEFS="-DNUM_IRQ=3"
OK: expected verified, got verified (errors: 0, states: 375) DEFS="-DNUM_IRQ=4"
OK: expected verified, got verified (errors: 0, states: 503) DEFS="-DNUM_IRQ=5"
OK: expected violated, got violated (errors: 1, states: 15) DEFS="-DBUG_DROP_REQUEST"
OK: expected violated, got violated (errors: 1, states: 15) DEFS="-DBUG_BASIC_FRAME_ONLY"
OK: expected violated, got violated (errors: 1, states: 23) DEFS="-DBUG_NO_RETURN_PENDING"
```

## Limitations

- The contents of the frames, the stack limit check (PSPLIM), and the
  alignment are not modeled.
- The IRQ entry and exit stubs are atomic (an IRQ is not nested in an IRQ).
  All external IRQs have the same priority, so they do not nest.
- `context_switch` itself is not modeled; it is the same function-call style
  switch as on the other architectures.
