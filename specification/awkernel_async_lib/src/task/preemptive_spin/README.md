# Preemptive fixed-priority scheduler that ensures priorities

This is a SPIN model of the fully-preemptive fixed-priority scheduling of Awkernel.
It verifies that priority inversion does not occur, neither within a scheduler nor between schedulers, and that a task which is ready to run is never hidden from the CPUs.

## Targets

- [awkernel_async_lib/src/scheduler.rs](../../../../../awkernel_async_lib/src/scheduler.rs)
- [awkernel_async_lib/src/scheduler/prioritized_fifo.rs](../../../../../awkernel_async_lib/src/scheduler/prioritized_fifo.rs)
- [awkernel_async_lib/src/scheduler/clustered.rs](../../../../../awkernel_async_lib/src/scheduler/clustered.rs)
- [awkernel_async_lib/src/task/preempt.rs](../../../../../awkernel_async_lib/src/task/preempt.rs)
- [awkernel_async_lib/src/task.rs](../../../../../awkernel_async_lib/src/task.rs)

## Model

### Preemption

A woken task always goes to the run queue of its scheduler, so every CPU can take it.
The preemption IPI is only a hint that tells a CPU to examine the run queues again.

- `wake_task` pushes the task to its run queue and calls `request_preemption`, with the global mutex (`lock_global_wake_get_mutex`, `GLOBAL_WAKE_GET_MUTEX` in Awkernel) held.
- `request_preemption` chooses the CPU whose effective priority is the lowest. If the woken task has a higher priority than it, the task is recorded as the claim of the CPU, and the IPI is sent.
  - `claim[cpu]` is the highest priority for which a preemption was requested to the CPU and is not handled yet.
  - The effective priority of a CPU is the higher one of the running task and the claim. Therefore, two tasks woken in a row request preemption to different CPUs.
  - `ipi_pending[cpu]` represents the IPI that is sent and is not delivered yet.
- `interrupt_handler` clears the claim and takes the head of the run queues only if the head has a higher priority than the running task (`get_next_if_each_scheduler`), with the global mutex held. Otherwise, the head stays in the run queue and keeps its position.
- `scheduler_get_next` (`get_next_task` in Awkernel) clears the claim too, because the CPU examines all the run queues there.
- A worker thread that runs no task drops a delivered IPI, because it takes the next task from the run queues by itself.

### Schedulers

Each task has `scheduler_type` in `TaskInfo`, and there is a run queue for each scheduler type (`queue[SCHEDULER_TYPE_NUM]`).
`scheduler_get_next` and `interrupt_handler` examine the run queues in the order of the priority of the scheduler types.

`SCHED_TYPE_PATTERN` chooses the assignment of the scheduler types.
The lower the value of a scheduler type, the higher the priority.

| SCHED_TYPE_PATTERN | task 0 | task 1 | task 2 | task 3 |
|---|---|---|---|---|
| 0 | 0 | 0 | 0 | 0 |
| 1 | 0 | 0 | 0 | 1 |
| 2 | 0 | 0 | 1 | 1 |
| 3 | 0 | 1 | 1 | 1 |

### CPU Affinity

`AFFINITY_PATTERN` chooses whether the clustered schedulers are modeled, and the CPUs on which each task may run.
The default is 0.

- If `AFFINITY_PATTERN` is 0, no task has CPU affinity. The model is the one described above, and [clustered.pml](./clustered.pml) is not used.
- Otherwise, scheduler type 0 is a clustered scheduler (`ClusteredScheduler` in Awkernel), and the model of [clustered.pml](./clustered.pml) is used. A task of scheduler type 0 may run only on the CPUs of the table below. The tasks of the other scheduler types may run on every CPU, whatever the table says.

| AFFINITY_PATTERN | task 0 | task 1 | task 2 | task 3 |
|---|---|---|---|---|
| 1 | 0, 1 | 0, 1 | 0, 1 | 0, 1 |
| 2 | 0, 1 | 1 | 1 | 0 |
| 3 | 0 | 0, 1 | 1 | 0 |

With CPU affinity, the head of a run queue differs from CPU to CPU, so it matters which CPU takes which task.
Therefore, a claim records its claimant, that is, the task that made the claim (`Claimant` in Awkernel).

- `claim_victim` chooses the victim among the CPUs on which the woken task may run. `claim[cpu]` is the claimant, and `claim_queued[cpu]` tells whether the claimant is still in its run queue.
- If a claim replaces another claim, the claimant of the replaced claim is displaced, and `request_preemption` makes a claim for it again. This applies to the tasks of every scheduler type: a task without affinity is displaced by a clustered task that may run only on that CPU.
- A CPU takes the claimant of its claim before the head of the run queues, if the claimant is a clustered task (`get_claimed`, `get_claimed_if` in Awkernel). This applies to both `scheduler_get_next` and `interrupt_handler`.
- If `interrupt_handler` does not take the clustered claimant because it does not preempt the running task, a claim is made for the claimant again.
- When a task is taken out of its run queue, the claims of the task are invalidated (`invalidate_claims`), so that no CPU takes it twice.

### Scenario

There are two CPUs and four tasks, and the smaller the task index, the higher the priority.
The scenario could cause the priority inversion presented in [this comment](https://github.com/tier4/awkernel/pull/255#issuecomment-2556669740).

1. `init` wakes task 3.
2. Task 3 wakes task 2, and blocks.
3. Task 2 wakes tasks 0 and 1 in an arbitrary order, and blocks. These wakes request preemption.
4. Tasks 0 and 1 unblock tasks 2 and 3, and terminate.
5. Tasks 2 and 3 terminate.

### Abstractions

- Every scheduler type uses the same algorithm (`PrioritizedFIFOScheduler`).
- Priorities are compared by the task index (`TaskInfo.id`) instead of `combine_priority`. This is sound because a task with a larger index is never assigned to a scheduler type of a higher priority.
- The following are not modeled: the time quantum of `PrioritizedRRScheduler`, voluntary preemption, failure of creating a worker thread, and panic of a task.
- If `AFFINITY_PATTERN` is 0, the claimant of a claim is not modeled. Without affinity, every CPU sees the same head of the run queues, so it does not matter which CPU takes which task.
- If `AFFINITY_PATTERN` is 0, `need_preemption` of a task is kept in the model, but Awkernel no longer has it. It is only written, and no property refers to it.
- The run queue of the clustered scheduler is ordered by the task index, as the other run queues are. In Awkernel, it is ordered by the deadline or the laxity.

## Subjects to be Verified

The stable state below means that no task is within the waking processing (`waking[t] == 0`), no IPI is pending, and no interrupt handler is running.

| # | LTL | Kind | Property |
|---|---|---|---|
| 1 | `eventually_terminate` | liveness | All tasks are eventually terminated. |
| 2 | `eventually_prerequisites` | liveness | The stable state is reached infinitely often, that is, the waking processing including preemption is eventually completed. |
| 3 | `ensure_priority` | safety | In the stable state, if both CPUs run tasks, every running task has a higher priority than every task which is `Runnable` or `Preempted`. |
| 4 | `runnable_is_queued` | safety | A task which is `Runnable` or `Preempted` and is not within the waking processing is in its run queue. No CPU holds such a task where the other CPUs cannot take it, and a task whose preemption is not performed is never taken out of the run queue. |
| 5 | `claim_implies_ipi` | safety | If a CPU has a claim, the IPI to the CPU is pending or being handled, or the CPU runs no task. A claim never remains without the CPU examining the run queues again. |

If `AFFINITY_PATTERN` is not 0, the properties are as follows.

- `ensure_priority` takes CPU affinity into account for `AFFINITY_PATTERN` 2 and 3: in the stable state, if both CPUs run tasks, no CPU runs a task of a lower priority than a task which is `Runnable` or `Preempted` and may run on the CPU.
- `no_stranded_task` is added as property 6 (safety). In the stable state, if both CPUs run tasks, task 0 or 1 does not wait for a CPU that runs a task of a higher priority, while that task may run on the other CPU and the other CPU runs a task of a lower priority than the waiting task. It is defined only for `AFFINITY_PATTERN` 2 and 3 with `SCHED_TYPE_PATTERN=0` (see [Limitation](#limitation)), and it is what detects a CPU that does not take the claimant of its claim (see [Mutation Tests](#mutation-tests)).
- `safety` is the conjunction of all the safety properties (3, 4, 5, and 6 if defined), which are verified in one run to save time. Each of them can still be verified alone by its name.
- The safety properties are written as never claims instead of LTL formulas, because the LTL translator of Spin does not accept formulas of this size.

The properties are defined in [ltl.pml](./ltl.pml), and the variables only for the verification are defined in [for_verification.pml](./for_verification.pml).

## How to Verify

```
$ bash verify_all.bash
```

This verifies every property for every pair of `AFFINITY_PATTERN` and `SCHED_TYPE_PATTERN`, 56 cases in total: 5 properties for each of the 4 configurations without affinity, and `safety`, `eventually_prerequisites` and `eventually_terminate` for each of the 12 configurations with affinity.
The cases run one by one, and it takes about 21 hours in total.
A case is verified as follows.

```
$ spin -DAFFINITY_PATTERN=0 -DSCHED_TYPE_PATTERN=0 -a preemptive.pml
$ gcc -O3 -DCOLLAPSE -DVECTORSZ=5000 -DNFAIR=3 -o pan pan.c
$ ./pan -a -n -m30000 -N runnable_is_queued
```

A case requires up to 42 GB of memory.
To prevent the verification from exhausting the memory, add `-DMEMLIM=<MB>` to the options of `gcc`, which makes `pan` stop at the limit.
`verify_all.bash` does it if the environment variable `MEMLIM` is set, and reports a case that stops at the limit as failed, because `pan` prints `errors: 0` for it too.

```
$ MEMLIM=48000 bash verify_all.bash
```

If an error is found, the counterexample is shown as follows.

```
$ spin -t -DAFFINITY_PATTERN=0 -DSCHED_TYPE_PATTERN=0 preemptive.pml
```

## Result

Every property holds for every pair of `AFFINITY_PATTERN` and `SCHED_TYPE_PATTERN`.
Spin Version 6.5.2 was used, and `pan` was compiled with `-DMEMLIM` (48000 at most) in addition to the options above.

### Without CPU affinity (`AFFINITY_PATTERN=0`)

| SCHED_TYPE_PATTERN | LTL | errors | states stored | memory (MB) | time (s) |
|---|---|---|---|---|---|
| 0 | `eventually_terminate` | 0 | 1.692e+08 | 13922 | 1220 |
| 0 | `eventually_prerequisites` | 0 | 3.136e+08 | 23248 | 2010 |
| 0 | `ensure_priority` | 0 | 1.758e+08 | 14355 | 610 |
| 0 | `runnable_is_queued` | 0 | 1.758e+08 | 14355 | 623 |
| 0 | `claim_implies_ipi` | 0 | 1.758e+08 | 14355 | 614 |
| 1 | `eventually_terminate` | 0 | 1.795e+08 | 14591 | 1300 |
| 1 | `eventually_prerequisites` | 0 | 3.314e+08 | 24398 | 2120 |
| 1 | `ensure_priority` | 0 | 1.861e+08 | 15025 | 650 |
| 1 | `runnable_is_queued` | 0 | 1.861e+08 | 15025 | 645 |
| 1 | `claim_implies_ipi` | 0 | 1.861e+08 | 15025 | 647 |
| 2 | `eventually_terminate` | 0 | 1.874e+08 | 15110 | 1360 |
| 2 | `eventually_prerequisites` | 0 | 3.458e+08 | 25340 | 2210 |
| 2 | `ensure_priority` | 0 | 1.940e+08 | 15543 | 675 |
| 2 | `runnable_is_queued` | 0 | 1.940e+08 | 15543 | 674 |
| 2 | `claim_implies_ipi` | 0 | 1.940e+08 | 15543 | 671 |
| 3 | `eventually_terminate` | 0 | 1.883e+08 | 15168 | 1360 |
| 3 | `eventually_prerequisites` | 0 | 3.475e+08 | 25453 | 2240 |
| 3 | `ensure_priority` | 0 | 1.949e+08 | 15602 | 677 |
| 3 | `runnable_is_queued` | 0 | 1.949e+08 | 15602 | 674 |
| 3 | `claim_implies_ipi` | 0 | 1.949e+08 | 15602 | 680 |

The output for `SCHED_TYPE_PATTERN=0` and `runnable_is_queued` is as follows.

```
(Spin Version 6.5.2 -- 6 December 2019)
        + Partial Order Reduction
        + Compression

Full statespace search for:
        never claim             + (runnable_is_queued)
        assertion violations    + (if within scope of claim)
        acceptance   cycles     + (fairness disabled)
        invalid end states      - (disabled by never claim)

State-vector 992 byte, depth reached 2390, errors: 0
1.75845e+08 states, stored
1.732459e+08 states, matched
3.490909e+08 transitions (= stored+matched)
 68803232 atomic steps
hash conflicts: 1.317147e+08 (resolved)

Stats on memory usage (in Megabytes):
172394.426      equivalent memory usage for states (stored*(State-vector + overhead))
12306.668       actual memory usage for states (compression: 7.14%)
                state-vector as stored = 37 byte + 36 byte overhead
 2048.000       memory used for hash table (-w28)
    1.831       memory used for DFS stack (-m30000)
    1.604       memory lost to fragmentation
14355.175       total actual memory usage

pan: elapsed time 623 seconds
pan: rate 282200.86 states/second
```

### With CPU affinity

| AFFINITY_PATTERN | SCHED_TYPE_PATTERN | LTL | errors | states stored | memory (MB) | time (s) |
|---|---|---|---|---|---|---|
| 1 | 0 | `safety` | 0 | 2.248e+08 | 17597 | 922 |
| 1 | 0 | `eventually_prerequisites` | 0 | 4.029e+08 | 37100 | 4600 |
| 1 | 0 | `eventually_terminate` | 0 | 2.167e+08 | 17053 | 1900 |
| 1 | 1 | `safety` | 0 | 2.379e+08 | 18452 | 979 |
| 1 | 1 | `eventually_prerequisites` | 0 | 4.255e+08 | 38570 | 3250 |
| 1 | 1 | `eventually_terminate` | 0 | 2.298e+08 | 17907 | 2000 |
| 1 | 2 | `safety` | 0 | 2.457e+08 | 18962 | 1000 |
| 1 | 2 | `eventually_prerequisites` | 0 | 4.405e+08 | 39549 | 3380 |
| 1 | 2 | `eventually_terminate` | 0 | 2.377e+08 | 18426 | 2060 |
| 1 | 3 | `safety` | 0 | 2.657e+08 | 20267 | 1080 |
| 1 | 3 | `eventually_prerequisites` | 0 | 4.763e+08 | 41860 | 3640 |
| 1 | 3 | `eventually_terminate` | 0 | 2.569e+08 | 19680 | 2230 |
| 2 | 0 | `safety` | 0 | 5.206e+06 | 459 | 19 |
| 2 | 0 | `eventually_prerequisites` | 0 | 8.675e+06 | 671 | 65 |
| 2 | 0 | `eventually_terminate` | 0 | 5.083e+06 | 452 | 45 |
| 2 | 1 | `safety` | 0 | 1.672e+07 | 1220 | 69 |
| 2 | 1 | `eventually_prerequisites` | 0 | 2.793e+07 | 2419 | 240 |
| 2 | 1 | `eventually_terminate` | 0 | 1.621e+07 | 1188 | 175 |
| 2 | 2 | `safety` | 0 | 1.629e+08 | 13281 | 693 |
| 2 | 2 | `eventually_prerequisites` | 0 | 2.920e+08 | 21549 | 2300 |
| 2 | 2 | `eventually_terminate` | 0 | 1.578e+08 | 12948 | 1420 |
| 2 | 3 | `safety` | 0 | 2.657e+08 | 20267 | 1120 |
| 2 | 3 | `eventually_prerequisites` | 0 | 4.763e+08 | 41860 | 3800 |
| 2 | 3 | `eventually_terminate` | 0 | 2.569e+08 | 19680 | 2350 |
| 3 | 0 | `safety` | 0 | 1.398e+07 | 1017 | 74 |
| 3 | 0 | `eventually_prerequisites` | 0 | 2.497e+07 | 2190 | 218 |
| 3 | 0 | `eventually_terminate` | 0 | 1.370e+07 | 1000 | 141 |
| 3 | 1 | `safety` | 0 | 3.372e+07 | 2384 | 146 |
| 3 | 1 | `eventually_prerequisites` | 0 | 6.000e+07 | 4565 | 468 |
| 3 | 1 | `eventually_terminate` | 0 | 3.273e+07 | 2817 | 303 |
| 3 | 2 | `safety` | 0 | 2.057e+08 | 16291 | 880 |
| 3 | 2 | `eventually_prerequisites` | 0 | 3.707e+08 | 27014 | 3000 |
| 3 | 2 | `eventually_terminate` | 0 | 1.994e+08 | 15879 | 1820 |
| 3 | 3 | `safety` | 0 | 2.067e+08 | 16356 | 892 |
| 3 | 3 | `eventually_prerequisites` | 0 | 3.731e+08 | 35203 | 3040 |
| 3 | 3 | `eventually_terminate` | 0 | 2.004e+08 | 15947 | 1820 |

For `AFFINITY_PATTERN=2` and `SCHED_TYPE_PATTERN=3`, the only clustered task is task 0, which may run on both CPUs, so the state space is the same as that of `AFFINITY_PATTERN=1`.

## Limitation

A running task is never moved to another CPU to make room for a task of a lower priority.
Therefore, a task whose affinity is wide can occupy the only CPU on which another task may run: it makes a claim to that CPU, or that CPU takes it from the run queue when the CPU becomes idle.
The latter task then waits, although the former could run on another CPU that runs a task of a lower priority than both.
`ensure_priority` allows this, because the waiting task has a lower priority than the task on every CPU on which it may run.

`no_stranded_task` states that this does not happen to tasks 0 and 1 in the scenario, and it is verified only for `AFFINITY_PATTERN` 2 and 3 with `SCHED_TYPE_PATTERN=0`, where the affinity leaves no choice of the CPU to the tasks that are preempted.
It is not a property of the scheduler in general. For example, it is violated for `AFFINITY_PATTERN=2` with `SCHED_TYPE_PATTERN=1`, where task 3 may run on both CPUs.
The same limitation exists in Awkernel.

## Mutation Tests

To confirm that properties 4 and 5 detect errors, the model was broken on purpose, and a counterexample was found for each of the following.

| Mutation | Violated property |
|---|---|
| `interrupt_handler` removes the head of the run queue even if the head does not preempt the running task. | `runnable_is_queued` |
| `interrupt_handler` does not clear the claim. | `claim_implies_ipi` |

The following mutation is not detected: no property is violated for `SCHED_TYPE_PATTERN=0`.

| Mutation | Verified properties |
|---|---|
| `scheduler_get_next` does not clear the claim. | `claim_implies_ipi`, `runnable_is_queued`, `ensure_priority` |

In the scenario, a claim that `scheduler_get_next` leaves is cleared by `interrupt_handler` afterwards, or remains only on a CPU that runs no task anymore.
Therefore, the model does not verify that `scheduler_get_next` needs to clear the claim.

For the model with CPU affinity, the following mutations are built into [clustered.pml](./clustered.pml), and a counterexample was found for each of them.

| Option of `spin` | Mutation | Configuration | Violated property |
|---|---|---|---|
| `-DMUTANT_NO_CLAIMANT` | A CPU takes the head of the run queues instead of the claimant of its claim. | `AFFINITY_PATTERN=2`, `SCHED_TYPE_PATTERN=0` | `no_stranded_task` |
| `-DMUTANT_NO_REREQUEST` | A claimant that loses its claim does not request preemption again. | `AFFINITY_PATTERN=3`, `SCHED_TYPE_PATTERN=0` | `ensure_priority` |
