# Time Keeper on a Single CPU

On a single CPU, CPU 0 also runs tasks, so the time keeper is driven by a
one-shot timer (tickless):

- (T1) the timer interrupt runs `timekeep()`,
- (T2) the idle loop runs `timekeep()` and waits for an interrupt with
  interrupts disabled, and
- (T3) a kick pends the wakeup IRQ, whose handler runs `timekeep()`.

To avoid unnecessary interrupts, a kick is issued only if the timer would
fire too late:

- a sleep registration kicks only if its deadline is earlier than the timer,
- an enqueue kicks only if the timer does not fire by the end of the time
  quantum of the running PrioritizedRR task, and
- `run_main()` runs `timekeep()` when it dispatches a PrioritizedRR task
  only if a task is queued and the timer does not fire by the end of the
  time quantum.

This is a SPIN model of the above.

## Targets

- [awkernel_async_lib/src/scheduler/timekeeper.rs](../../../../../awkernel_async_lib/src/scheduler/timekeeper.rs)
- [awkernel_async_lib/src/scheduler.rs](../../../../../awkernel_async_lib/src/scheduler.rs) (`wake_task`, `sleep_task`)
- [awkernel_async_lib/src/scheduler/prioritized_rr.rs](../../../../../awkernel_async_lib/src/scheduler/prioritized_rr.rs) (`invoke_preemption_tick`)
- [awkernel_async_lib/src/task.rs](../../../../../awkernel_async_lib/src/task.rs) (`run_main`, `arm_time_quantum`)
- [awkernel_async_lib/src/task/preempt.rs](../../../../../awkernel_async_lib/src/task/preempt.rs) (`do_preemption`)

## Model

All tasks are PrioritizedRR tasks of the same priority.

- Task S sleeps for 1, 2, or `Q + 2` ticks repeatedly (`Q` is the time quantum).
- `NUM_BUSY` tasks never yield.

The kernel takes no time. The time advances only while the CPU runs a busy
task, or waits for an interrupt in the idle loop, and no interrupt is
pending. Interrupt handlers run atomically at any point where interrupts are
enabled. A preemption request escapes from the running task (`unless`), and
the preempted task, including S in the middle of a sleep registration,
resumes later.

## Subjects to be Verified

Right before the time advances:

1. DEADLINE: a sleep deadline never passes while S is blocked.
2. QUANTUM: a busy task never runs beyond its time quantum while another
   task is queued.

To confirm that the model detects violations, bugs can be injected:

| Definition | Bug |
|------------|-----|
| `BUG_NO_DISPATCH_ARM` | `run_main()` does not arm the time quantum. |
| `BUG_SKIP_SLEEP_KICK` | A sleep registration never kicks. |
| `BUG_SKIP_ENQUEUE_KICK` | An enqueue never kicks. |
| `BUG_LATE_TIMER` | A kick is suppressed even if the timer fires one tick after the requested time. |

`STALE_QUANTUM_END` is not a bug: if `do_preemption()` did not record the
time quantum of the next task, the earlier end of the quantum of the
previous task would remain, which only makes kicks more likely.

## Run

```text
$ ./run.sh
```

## Result

```text
OK: expected verified, got verified (errors: 0, states: 9542) DEFS="-DNUM_BUSY=0"
OK: expected verified, got verified (errors: 0, states: 2538) DEFS="-DNUM_BUSY=1"
OK: expected verified, got verified (errors: 0, states: 2120) DEFS="-DNUM_BUSY=2"
OK: expected verified, got verified (errors: 0, states: 16182) DEFS="-DNUM_BUSY=0 -DMAX_T=40"
OK: expected verified, got verified (errors: 0, states: 3467) DEFS="-DNUM_BUSY=3 -DMAX_T=40"
OK: expected violated, got violated (errors: 1, states: 345) DEFS="-DNUM_BUSY=2 -DBUG_NO_DISPATCH_ARM"
OK: expected violated, got violated (errors: 1, states: 23) DEFS="-DNUM_BUSY=1 -DBUG_SKIP_SLEEP_KICK"
OK: expected violated, got violated (errors: 1, states: 39) DEFS="-DNUM_BUSY=2 -DBUG_SKIP_ENQUEUE_KICK"
OK: expected violated, got violated (errors: 1, states: 495) DEFS="-DNUM_BUSY=2 -DBUG_LATE_TIMER"
OK: expected verified, got verified (errors: 0, states: 2299) DEFS="-DNUM_BUSY=2 -DSTALE_QUANTUM_END"
```

## Limitations

- Only PrioritizedRR tasks of the same priority are modeled. A task of
  another scheduler only clears the recorded time quantum, which makes
  enqueues not kick; that is correct because no time quantum is running.
- The recorded timer equals the actual one. The implementation records a
  time no earlier than the actual one, which only makes kicks more likely.
- `timekeep()` re-runs `wake_task()` at most once when the sleep handler
  enqueues a task (the implementation allows up to four runs).
