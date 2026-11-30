# Single CPU

Awkernel runs on a single CPU as well as on multiple CPUs.
The same binary works in both cases; the mode is decided at run time by
`awkernel_lib::cpu::num_cpu()`.

- x86_64 and AArch64: boot QEMU with `-smp 1`.
- Linux / macOS (`std`): `AWKERNEL_NUM_CPU=1 make run-std`.
- Armv8-M (Cortex-M55) is always a single CPU.

## Worker CPUs

With two or more CPUs, CPU 0 (the primary CPU) does not execute tasks.
It keeps time (wakes up sleeping tasks, rotates PrioritizedRR tasks) and
wakes up the other CPUs (the workers).
With a single CPU, CPU 0 is the primary CPU and the only worker.

The definition of the workers is in
[awkernel_lib/src/cpu.rs](https://github.com/tier4/awkernel/blob/main/awkernel_lib/src/cpu.rs).

```rust
/// Return the ID of the first worker CPU.
/// CPU 0 is a worker only if there is a single CPU.
pub const fn first_worker(num_cpus: usize) -> usize {
    if num_cpus <= 1 {
        0
    } else {
        1
    }
}
```

`worker_range()`, `all_workers()`, and `worker_cpus()` are derived from it,
and the schedulers use them instead of assuming that CPU 0 is not a worker.

The size of the per-CPU arrays is `NUM_MAX_CPU`, which is set at compile time
by the `AWKERNEL_NUM_MAX_CPU` environment variable (default: 512).
The Armv8-M targets of the Makefile set it to 1.

## Time Keeper

The time keeper is defined in
[awkernel_async_lib/src/scheduler/timekeeper.rs](https://github.com/tier4/awkernel/blob/main/awkernel_async_lib/src/scheduler/timekeeper.rs).
It calls `wake_task()` of the scheduler, which

1. rotates the running PrioritizedRR tasks whose time quanta have expired,
2. wakes up the sleeping tasks whose deadlines have passed, and
3. returns the time until the next deadline (a sleep or a time quantum).

With two or more CPUs, CPU 0 runs it in a loop and sleeps until the next
deadline. With a single CPU, CPU 0 runs tasks, so the time keeper is driven
by a one-shot timer (tickless) and runs `timekeep()`, which calls
`wake_task()` and sets the timer to the next deadline, from

| | Context | Trigger |
|-|---------|---------|
| T1 | Interrupt handler | The timer interrupt. |
| T2 | `run_main()` | The CPU becomes idle. After `timekeep()`, the CPU waits for an interrupt with interrupts disabled, so that an interrupt that becomes pending after the check of the run queues wakes the CPU up. |
| T3 | Interrupt handler | A kick (`kick_timekeeper()`), which pends the wakeup IRQ on the CPU itself. |

A kick never runs `timekeep()` inline, because kicks are issued with the
locks held that `timekeep()` may take.

### Suppressing Kicks

A kick costs an interrupt and a run of `timekeep()`. With multiple CPUs,
every enqueue and every new sleep wakes CPU 0 up, but most of them do not
change the next deadline. So, with a single CPU, the time keeper records
when the timer fires, and kicks only if the timer would fire too late.

- `kick_timekeeper_by(deadline)`: a new sleep kicks only if its deadline is
  earlier than the timer.
- `kick_timekeeper_on_enqueue()`: an enqueue kicks only if a PrioritizedRR
  task is running and the timer does not fire by the end of its time
  quantum. The run queues affect the time keeper only through the time
  quantum (there is no worker to wake up).
- `arm_time_quantum()`: when `run_main()` dispatches a PrioritizedRR task
  without an enqueue (e.g. after the running task blocks), it runs
  `timekeep()` only if a task is queued and the timer does not fire by the
  end of the time quantum. Without this, the task would never be rotated.

The invariant is that the timer fires no later than the earliest sleep
deadline and, while a PrioritizedRR task is running and a task is queued,
the end of its time quantum. A pending kick counts as a timer that fires
now. The end of the time quantum is recorded by
`TaskInfo::update_last_executed()`, which is called whenever a task is
dispatched.

For example, a ping-pong over channels between PrioritizedFIFO tasks kicked
the time keeper twice per round trip, and 99.97% of the kicks found nothing
to do. With the suppression, it became four times faster on QEMU.

The time keeper and the suppression are verified by a SPIN model in
[specification/awkernel_async_lib/src/scheduler/timekeeper_single_cpu](https://github.com/tier4/awkernel/tree/main/specification/awkernel_async_lib/src/scheduler/timekeeper_single_cpu).

### Differences from Multiple CPUs

- The time keeper interrupts the running task. The interrupt latency of the
  other devices is bounded by the execution time of T1, which is
  proportional to the number of the tasks whose deadlines pass at the same
  time.
- A deadline shorter than the minimum duration of the timer (10 us) is
  handled by running `wake_task()` again in `timekeep()`, instead of polling.
- On `std`, there is no timer interrupt and no preemption. The time keeper
  runs in `run_main()` at every dispatch and when idle, and a task that never
  yields blocks the other tasks.
