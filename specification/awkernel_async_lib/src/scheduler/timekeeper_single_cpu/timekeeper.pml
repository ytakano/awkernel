/*
 * Time keeper on a single CPU (tickless).
 *
 * Targets:
 * - awkernel_async_lib/src/scheduler/timekeeper.rs
 *   (timekeep, kick_timekeeper_by, kick_timekeeper_on_enqueue,
 *    arm_time_quantum, note_dispatch, idle)
 * - awkernel_async_lib/src/scheduler.rs (wake_task, sleep_task)
 * - awkernel_async_lib/src/scheduler/prioritized_rr.rs
 *   (invoke_preemption_tick)
 * - awkernel_async_lib/src/task.rs (run_main, arm_time_quantum)
 * - awkernel_async_lib/src/task/preempt.rs (do_preemption)
 *
 * All tasks are PrioritizedRR tasks of the same priority.
 * - Task 0 (S) sleeps for 1, 2, or LONG_SLEEP ticks repeatedly. A sleep
 *   longer than the time quantum lets the quantum be the earliest deadline.
 * - Tasks 1..NUM_BUSY never yield.
 *
 * Abstraction of time:
 * The kernel takes no time. Time advances only while the CPU runs a busy
 * task, or waits for an interrupt in the idle loop, and no interrupt is
 * pending. The one-shot timer raises its interrupt when the time reaches
 * its deadline.
 *
 * Properties (asserted right before the time advances):
 * - DEADLINE: a sleep deadline never passes while S is blocked.
 * - QUANTUM: a busy task never runs beyond its time quantum while another
 *   task is queued.
 *
 * Bugs injected to confirm that the model detects them (-D...):
 * - BUG_NO_DISPATCH_ARM: run_main does not arm the time quantum.
 * - BUG_SKIP_SLEEP_KICK: a sleep registration never kicks.
 * - BUG_SKIP_ENQUEUE_KICK: an enqueue never kicks.
 * - BUG_LATE_TIMER: a kick is suppressed even if the timer fires one tick
 *   after the requested time.
 *
 * Not a bug (-DSTALE_QUANTUM_END): do_preemption does not record the time
 * quantum of the next task, so the end of the quantum of the previous task,
 * which is earlier, remains. It only makes kicks more likely.
 */

#ifndef NUM_BUSY
#define NUM_BUSY 2
#endif

#define NUM_TASK (NUM_BUSY + 1)
#define S 0
#define NONE 255
#define INF 255

#define Q 3         /* time quantum */
#define LONG_SLEEP (Q + 2) /* a sleep longer than the time quantum */

#ifndef MAX_T
#define MAX_T 24    /* the time stops here */
#endif

/* Time. */
byte now = 0;

/* PRIMASK of the thread context (true: interrupts are enabled). */
bool int_en = true;

/* One-shot timer (hardware). */
bool hw_set = false;
byte hw_at = 0;

/* Pending interrupts. */
bool irq_timer = false;
bool irq_wakeup = false;
bool irq_preempt = false;

/* The preemption request set by the preemption IRQ handler, which is
 * performed by PendSV and the trampoline in the thread context. */
bool do_preempt = false;

/* timekeeper::deadline: the recorded timer and the time quantum. */
bool rec_set = false;
byte rec_at = 0;
bool q_set = false;
byte q_end = 0;

/* Scheduler. */
chan rq = [NUM_TASK] of { byte };
byte current = NONE;
byte last_exec = 0;
byte pending = NONE; /* preemption pending task */

/* Task S. */
bool s_sleeping = false; /* the sleep handler is registered */
byte s_dl = 0;           /* deadline of the sleep handler */
bool s_blocked = false;  /* S returned Pending and is not runnable */
bool s_woken = false;    /* the handler ran before S returned Pending */
byte s_pc = 0;           /* 0: start, 1: registered, 2: kicked */

/* Thread state for the time abstraction. */
#define TS_OTHER 0
#define TS_BUSY 1
#define TS_IDLE 2
byte ts = TS_OTHER;

/* ---------------------------------------------------------------------- */

inline set_timer(d) {
    /* timekeep(): timer::reset() and then deadline::set_timer() */
    hw_set = true;
    hw_at = now + d;
    rec_set = true;
    rec_at = hw_at;
}

inline note_dispatch() {
    /* TaskInfo::update_last_executed() of an RR task */
    last_exec = now;
    q_set = true;
    q_end = now + Q;
}

/* kick_single_cpu(Some(by)): called with interrupts disabled. */
inline kick_by(by) {
    if
#ifdef BUG_LATE_TIMER
    :: rec_set && rec_at <= by + 1 -> skip
#else
    :: rec_set && rec_at <= by -> skip /* the timer fires by `by` */
#endif
    :: else ->
        rec_set = true;
        rec_at = now;
        irq_wakeup = true
    fi
}

/* kick_timekeeper_on_enqueue(): called with interrupts disabled. */
inline kick_on_enqueue() {
#ifdef BUG_SKIP_ENQUEUE_KICK
    skip
#else
    if
    :: q_set -> kick_by(q_end)
    :: else -> skip
    fi
#endif
}

/* wake_task(): one pass. Enqueues by the sleep handler set `kicked`. */
inline wake_task_once() {
    qw = INF;

    /* invoke_preemption_tick() for the running RR task */
    if
    :: current != NONE ->
        if
        :: now - last_exec >= Q ->
            if
            :: pending == NONE && len(rq) > 0 ->
                /* rotate */
                rq?pending;
                irq_preempt = true;
                qw = INF
            :: pending != NONE ->
                irq_preempt = true;
                qw = Q
            :: else ->
                /* nothing to rotate with: restart the quantum */
                note_dispatch();
                qw = Q
            fi
        :: else ->
            qw = last_exec + Q - now
        fi
    :: else -> skip
    fi;

    /* SleepingTasks::wake_task() */
    if
    :: s_sleeping && s_dl <= now ->
        s_sleeping = false;
        if
        :: s_blocked -> s_blocked = false; rq!S; kicked = true
        :: else -> s_woken = true
        fi
    :: else -> skip
    fi;

    if
    :: len(rq) == 0 -> qw = INF
    :: else -> skip
    fi;

    dur = qw;
    if
    :: s_sleeping && s_dl - now < dur -> dur = s_dl - now
    :: else -> skip
    fi
}

/* timekeep(): called with interrupts disabled (atomic). */
inline timekeep() {
    kicked = false;
    wake_task_once();
    if
    :: kicked -> kicked = false; wake_task_once()
    :: else -> skip
    fi;

    if
    :: dur != INF -> set_timer(dur)
    :: else -> hw_set = false; rec_set = false
    fi
}

/* ---------------------------------------------------------------------- */

/* Interrupt handlers. They run to completion with interrupts disabled. */
active proctype irq() {
    byte qw, dur;
    bool kicked;

end_irq:
    do
    :: atomic { int_en && irq_timer -> irq_timer = false; timekeep() }
    :: atomic { int_en && irq_wakeup -> irq_wakeup = false; timekeep() }
    :: atomic {
        int_en && irq_preempt ->
            irq_preempt = false;
            if
            :: current != NONE && pending != NONE -> do_preempt = true
            :: else -> skip
            fi
       }
    od
}

/* Time. */
active proctype clock() {
end_clock:
    do
    :: atomic {
        now < MAX_T &&
        ((int_en && ts == TS_BUSY) || ts == TS_IDLE) &&
        !irq_timer && !irq_wakeup && !irq_preempt && !do_preempt ->

            /* DEADLINE */
            assert(!(s_blocked && s_sleeping && s_dl <= now));

            /* QUANTUM */
            assert(!(ts == TS_BUSY && current != NONE && current != S &&
                     len(rq) > 0 && now - last_exec >= Q));

            now++;

            if
            :: hw_set && hw_at <= now -> hw_set = false; irq_timer = true
            :: else -> skip
            fi
       }
    od
}

/* CPU 0: run_main() and the tasks. */
active proctype cpu() {
    byte qw, dur, prev, k, by;
    bool kicked, covered;
    byte i;

    /* Spawn the tasks. */
    atomic {
        for (i : 0 .. NUM_TASK - 1) {
            rq!i
        }
    }

dispatch:
    /* run_main(): get_next_task() */
    atomic {
        ts = TS_OTHER;
        if
        :: nempty(rq) -> rq?current; note_dispatch()
        :: empty(rq) -> current = NONE
        fi
    }

    if
    :: current == NONE -> goto idle
    :: else -> skip
    fi;

    /* arm_time_quantum() */
#ifndef BUG_NO_DISPATCH_ARM
    if
    :: len(rq) == 0 -> skip
    :: else ->
        atomic { covered = (q_set && rec_set && rec_at <= q_end) };
        if
        :: !covered -> atomic { timekeep() }
        :: else -> skip
        fi
    fi;
#endif

run_task:
    {
        if
        :: current == S ->
            /* sleep(): sleep_task() */
            if
            :: s_pc == 0 ->
                atomic {
                    /* `by` is taken before the registration. */
                    if
                    :: k = 1
                    :: k = 2
                    :: k = LONG_SLEEP
                    fi;
                    by = now + k;
                    s_sleeping = true;
                    s_dl = now + k;
                    s_woken = false;
                    s_pc = 1
                }
            :: else -> skip
            fi;

            if
            :: s_pc == 1 ->
                atomic {
#ifndef BUG_SKIP_SLEEP_KICK
                    kick_by(by);
#endif
                    s_pc = 2
                }
            :: else -> skip
            fi;

            /* The future returns Pending. */
            atomic {
                int_en = false;
                s_pc = 0;
                if
                :: s_woken -> rq!S; kick_on_enqueue()
                :: else -> s_blocked = true
                fi;
                current = NONE;
                int_en = true
            };
            goto dispatch
        :: else ->
            /* A busy task never yields. The time advances only here, and
             * only a preemption escapes from here. */
            ts = TS_BUSY;
end_busy:
            false
        fi
    } unless {
        int_en && do_preempt
    };

    /* PendSV, the trampoline, and do_preemption() */
    atomic {
        ts = TS_OTHER;
        int_en = false;
        do_preempt = false;
        prev = current;
        current = pending;
        pending = NONE;
#ifdef STALE_QUANTUM_END
        last_exec = now;
#else
        note_dispatch();
#endif
    };

    /* The preempted task is enqueued again. */
    atomic {
        rq!prev;
        kick_on_enqueue();
        int_en = true
    };

    goto run_task;

idle:
    /* timekeeper::idle() */
    atomic {
        int_en = false;
        timekeep();
        if
        :: nempty(rq) -> int_en = true
        :: empty(rq) -> ts = TS_IDLE
        fi
    };

    if
    :: ts == TS_IDLE ->
        /* WFI with interrupts disabled. */
end_idle:
        atomic {
            (irq_timer || irq_wakeup || irq_preempt) ->
                ts = TS_OTHER;
                int_en = true
        }
    :: else -> skip
    fi;

    goto dispatch
}
