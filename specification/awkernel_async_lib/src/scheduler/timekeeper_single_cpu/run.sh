#!/bin/sh
# Verify the model, and confirm that the injected bugs are detected.
set -u

check() {
    expect=$1
    shift
    make clean >/dev/null
    make DEFS="$*" run >out.txt 2>&1
    errors=$(sed -n 's/.*errors: \([0-9]*\).*/\1/p' out.txt)
    if [ -e timekeeper.pml.trail ]; then
        result=violated
    else
        result=verified
    fi
    if [ "$result" = "$expect" ] && [ "$errors" != "" ]; then
        status=OK
    else
        status=NG
    fi
    states=$(sed -n 's/^ *\([0-9.e+]*\) states, stored.*/\1/p' out.txt)
    echo "$status: expected $expect, got $result (errors: $errors, states: $states) DEFS=\"$*\""
}

for n in 0 1 2; do
    check verified -DNUM_BUSY=$n
done
check verified -DNUM_BUSY=0 -DMAX_T=40
check verified -DNUM_BUSY=3 -DMAX_T=40

check violated -DNUM_BUSY=2 -DBUG_NO_DISPATCH_ARM
check violated -DNUM_BUSY=1 -DBUG_SKIP_SLEEP_KICK
check violated -DNUM_BUSY=2 -DBUG_SKIP_ENQUEUE_KICK
check violated -DNUM_BUSY=2 -DBUG_LATE_TIMER
check verified -DNUM_BUSY=2 -DSTALE_QUANTUM_END

make clean >/dev/null
rm -f out.txt
