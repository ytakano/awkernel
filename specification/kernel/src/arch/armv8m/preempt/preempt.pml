/*
 * Preemption on Armv8-M by a Thread-mode trampoline (PendSV).
 *
 * Target: kernel/src/arch/armv8m/preempt.rs
 *
 * A thread is switched only by the function-call style `context_switch` in
 * `preemption()`, which is called by the trampoline in Thread mode.
 * This model verifies the protocol between the IRQ handler, PendSV, and the
 * trampoline, which manipulates the exception frames on the thread stacks.
 *
 * - The PREEMPT IRQ handler sets PREEMPT_REQUEST and pends PendSV.
 * - PendSV, if RETURN_PENDING, discards its own frame and pops the saved
 *   EXC_RETURN. Then, if PREEMPT_REQUEST, it pushes the EXC_RETURN and a fake
 *   basic frame, and returns to the trampoline with PRIMASK = 1.
 * - The trampoline calls preemption(), which may switch to the other thread
 *   (also in the trampoline). Then it sets RETURN_PENDING, pends PendSV, and
 *   enables interrupts.
 *
 * Two threads. Thread 0 runs a task. Thread 1 has been preempted, and is in
 * preemption() called by the trampoline.
 *
 * An IRQ may be taken whenever PRIMASK = 0 in Thread mode, and in PendSV
 * before `cpsid i` (nesting). An IRQ may or may not request a preemption.
 * Each frame of an exception taken from Thread mode is a basic or an extended
 * (FP) frame.
 *
 * Bugs injected to confirm that the model detects them (-D...):
 * - BUG_DROP_REQUEST: PendSV does not handle a request after a return.
 * - BUG_BASIC_FRAME_ONLY: PendSV discards its own frame as a basic frame.
 * - BUG_NO_RETURN_PENDING: the trampoline does not set RETURN_PENDING.
 */

#ifndef NUM_IRQ
#define NUM_IRQ 3   /* the number of IRQs */
#endif

#define D 12        /* the maximum depth of a stack */

/* Kinds of stack entries. */
#define ORIG 1      /* the exception frame of the task (the original frame) */
#define XR 2        /* the saved EXC_RETURN and a padding word */
#define FAKE 3      /* the fake basic frame to the trampoline */
#define PF 4        /* the exception frame of the trampoline */

/* Program counter of a thread. */
#define TASK 1      /* the task (PRIMASK = 0) */
#define TR_START 2  /* the start of the trampoline (PRIMASK = 1) */
#define TR_IN 3     /* in preemption() (PRIMASK = 1) */
#define TR_AFTER 4  /* after preemption() (PRIMASK = 1) */
#define TR_SPIN 5   /* after `cpsie i`, waiting for PendSV (PRIMASK = 0) */

/* Stacks: kind and FType (1: basic, 0: extended) of each entry. */
byte kind[2 * D];
bit ftype[2 * D];
byte sp[2];

byte cur = 0;      /* the running thread */
byte pc[2];
bit primask = 0;

bool preempt_request = false;
bool return_pending = false;
bool pendsv = false;   /* PendSV is pending */
byte irqs = 0;         /* the number of IRQs taken */

/* The exception being handled. */
bit exc_ft;            /* FType of EXC_RETURN */
bit primask_after;     /* PRIMASK after the exception return */
bool returned = false; /* used only by BUG_DROP_REQUEST */

#define TOP(t) ((t) * D + sp[t] - 1)

inline push(t, k, f) {
    assert(sp[t] < D);
    kind[(t) * D + sp[t]] = k;
    ftype[(t) * D + sp[t]] = f;
    sp[t]++
}

inline pop(t) {
    assert(sp[t] > 0);
    sp[t]--;
    kind[(t) * D + sp[t]] = 0;
    ftype[(t) * D + sp[t]] = 0
}

/* Exception entry from Thread mode: the hardware pushes a frame. */
inline exception_entry() {
    assert(pc[cur] == TASK || pc[cur] == TR_SPIN);
    if
    :: f = 0
    :: f = 1
    fi;
    if
    :: pc[cur] == TASK -> push(cur, ORIG, f)
    :: else -> push(cur, PF, f)
    fi;
    exc_ft = f
}

/* The body of the PREEMPT IRQ handler (or another IRQ). */
inline irq_body() {
    irqs++;
    if
    :: preempt_request = true; pendsv = true /* request_preemption() */
    :: skip                                   /* another IRQ */
    fi
}

/* armv8m_pendsv() */
inline pendsv_body() {
    if
    :: return_pending ->
        return_pending = false;

        /* Discard the frame of this PendSV. */
        assert(kind[TOP(cur)] == PF);
#ifdef BUG_BASIC_FRAME_ONLY
        assert(ftype[TOP(cur)] == 1);
#else
        assert(ftype[TOP(cur)] == exc_ft);
#endif
        pop(cur);

        /* Pop the EXC_RETURN of the original frame. */
        assert(kind[TOP(cur)] == XR);
        exc_ft = ftype[TOP(cur)];
        pop(cur);
#ifdef BUG_DROP_REQUEST
        returned = true;
#endif
    :: else -> skip
    fi;

    if
    :: preempt_request && !returned ->
        preempt_request = false;
        push(cur, XR, exc_ft);
        push(cur, FAKE, 1);
        exc_ft = 1;
        primask_after = 1
    :: else ->
        primask_after = 0
    fi;
    returned = false
}

/* The exception return. Tail-chain PendSV if it is pending and enabled. */
inline exception_return() {
    do
    :: pendsv && primask_after == 0 ->
        /* Tail-chaining: no unstacking, EXC_RETURN is reused. */
        pendsv = false;
        pendsv_body()
    :: else ->
        break
    od;

    primask = primask_after;

    /* The hardware pops the frame. */
    assert(sp[cur] > 0);
    assert(ftype[TOP(cur)] == exc_ft);
    if
    :: kind[TOP(cur)] == ORIG ->
        pop(cur);
        pc[cur] = TASK;

        /* The original frame is restored. */
        assert(sp[cur] == 0);
        assert(primask == 0);

        /* A preemption request is never lost. */
        assert(!preempt_request || pendsv)
    :: kind[TOP(cur)] == FAKE ->
        pop(cur);
        pc[cur] = TR_START;
        assert(primask == 1)
    :: kind[TOP(cur)] == PF ->
        /* The trampoline would spin forever. */
        assert(false)
    :: else ->
        assert(false)
    fi
}

active proctype cpu() {
    bit f;

    pc[0] = TASK;

    /* Thread 1 was preempted, and is in preemption(). */
    push(1, ORIG, 0);
    push(1, XR, 0);
    pc[1] = TR_IN;

end:
    do
    /* An IRQ from Thread mode. */
    :: atomic {
        primask == 0 && irqs < NUM_IRQ && (pc[cur] == TASK || pc[cur] == TR_SPIN) ->
            exception_entry();
            irq_body();
            primask_after = 0;
            exception_return()
       }

    /* PendSV from Thread mode. */
    :: atomic {
        primask == 0 && pendsv && (pc[cur] == TASK || pc[cur] == TR_SPIN) ->
            exception_entry();
            pendsv = false;

            /* An IRQ may be nested before `cpsid i`. */
            if
            :: irqs < NUM_IRQ -> irq_body()
            :: skip
            fi;

            pendsv_body();
            exception_return()
       }

    /* The trampoline calls preemption(). */
    :: atomic { pc[cur] == TR_START -> assert(primask == 1); pc[cur] = TR_IN }

    /* preemption() returns, or switches to the other thread. */
    :: atomic { pc[cur] == TR_IN -> pc[cur] = TR_AFTER }
    :: atomic {
        pc[cur] == TR_IN ->
            cur = 1 - cur;
            assert(pc[cur] == TR_IN)
       }

    /* After preemption(): return to the original frame by PendSV. */
    :: atomic {
        pc[cur] == TR_AFTER ->
#ifndef BUG_NO_RETURN_PENDING
            return_pending = true;
#endif
            pendsv = true;
            primask = 0;
            pc[cur] = TR_SPIN
       }
    od
}
