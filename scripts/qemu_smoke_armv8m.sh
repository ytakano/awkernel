#!/bin/sh
# Smoke tests of Armv8-M (Cortex-M55) on QEMU `mps3-an547`.
#
# Each case builds the kernel with a test application, boots it on QEMU, and
# waits until the expected log lines appear. A case fails if they do not
# appear in time, or if the log contains "[FAIL]", "panic", or a fault.
#
# Usage (from the `awkernel/` directory): scripts/qemu_smoke_armv8m.sh
# Requires `qemu-system-arm` with the `mps3-an547` machine (QEMU 8.0 or later).
set -eu

KERNEL=target/thumbv8m.main-none-eabihf/release/awkernel
LOG_DIR="${LOG_DIR:-$(mktemp -d)}"
mkdir -p "$LOG_DIR"

# The panic strategy of the cases (PANIC=unwind or abort of the Makefile).
PANIC=unwind

# run_case NAME FEATURES PATTERN COUNT TIMEOUT_SEC [INPUT]
#   Pass if PATTERN appears COUNT times within TIMEOUT_SEC seconds.
#   INPUT is sent to the serial port 3 seconds after the boot.
run_case() {
    name=$1
    features=$2
    pattern=$3
    count=$4
    limit=$5
    input=${6:-}
    log="$LOG_DIR/$name.log"
    allow_panic=${ALLOW_PANIC:-}

    echo "=== $name"

    if [ -n "$features" ]; then
        make armv8m RELEASE=1 PANIC="$PANIC" OPT="--release --features $features"
    else
        make armv8m RELEASE=1 PANIC="$PANIC"
    fi

    (sleep 3; printf '%s' "$input"; sleep "$limit") |
        qemu-system-arm -M mps3-an547 -kernel "$KERNEL" -nographic \
            -monitor none -serial stdio >"$log" 2>&1 &
    pid=$!

    result=timeout
    elapsed=0
    while [ "$elapsed" -lt "$limit" ]; do
        sleep 1
        elapsed=$((elapsed + 1))

        if grep -a -q -e '\[FAIL\]' -e 'Fault' -e 'not caught' "$log" ||
            { [ -z "$allow_panic" ] && grep -a -q -e 'panic' "$log"; }; then
            result=fail
            break
        fi

        if [ "$(grep -a -c -F -e "$pattern" "$log")" -ge "$count" ]; then
            result=pass
            break
        fi

        if ! kill -0 "$pid" 2>/dev/null; then
            result=exited
            break
        fi
    done

    pkill -f "qemu-system-arm -M mps3-an547 -kernel $KERNEL" 2>/dev/null || true
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true

    if [ "$result" != pass ]; then
        echo "--- $name: $result after ${elapsed}s, log: $log"
        cat "$log"
        exit 1
    fi

    echo "--- $name: pass (${elapsed}s)"
}

# Boot up to the shell (timer, time keeper, and sleep), and evaluate an
# expression input to the shell (UART RX interrupt).
run_case boot "" "83810205" 1 30 "$(printf '(* 12345 6789)\r')"

# Without preemption: DAG (pubsub) and sleep.
run_case dag_no_preempt "no_preempt,test_dag" "value=13 in reactor_node4" 1 60

# The PrioritizedRR quantum is armed when a task is dispatched without an
# enqueue (tickless time keeper on a single CPU).
run_case rr_dispatch_quantum test_rr_dispatch_quantum "test_rr_dispatch_quantum: [OK]" 1 30

# FP registers are preserved across preemptions (PendSV trampoline).
# 4 tasks x 10 rounds.
run_case fp_preemption test_fp_preemption "test_fp_preemption: task" 40 120

# Panics are unwound and caught (ARM EHABI): in tasks, in an interrupt
# handler, and in a task that has been preempted.
# 8 cases: drops, no panic, nested, fp registers, caught in task, task, irq,
# and preempted task.
# (Whether `VAR=value function` keeps VAR after the call depends on the
# shell, so set and reset it explicitly.)
ALLOW_PANIC=1
run_case panic_unwind test_panic_unwind "[OK]" 8 60
ALLOW_PANIC=

# panic=abort still boots.
PANIC=abort
run_case boot_panic_abort "" "Start [Awkernel] shell." 1 30
PANIC=unwind

echo "All smoke tests passed. Logs: $LOG_DIR"
