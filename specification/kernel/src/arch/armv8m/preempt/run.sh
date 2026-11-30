#!/bin/sh
# Verify the model, and confirm that the injected bugs are detected.
set -u

check() {
    expect=$1
    shift
    make clean >/dev/null
    make DEFS="$*" run >out.txt 2>&1
    errors=$(sed -n 's/.*errors: \([0-9]*\).*/\1/p' out.txt)
    if [ -e preempt.pml.trail ]; then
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

for n in 1 2 3 4 5; do
    check verified -DNUM_IRQ=$n
done

check violated -DBUG_DROP_REQUEST
check violated -DBUG_BASIC_FRAME_ONLY
check violated -DBUG_NO_RETURN_PENDING

make clean >/dev/null
rm -f out.txt
