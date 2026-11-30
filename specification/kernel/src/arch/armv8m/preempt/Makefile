# $(DEFS): extra definitions, e.g. -DNUM_IRQ=4 -DBUG_DROP_REQUEST

pan.c: preempt.pml
	spin -a $(DEFS) $<

pan: pan.c
	gcc -O2 -DSAFETY -DCOLLAPSE -DMEMLIM=8000 -o $@ $<

run: pan
	rm -f *.trail
	./pan -m100000

trail:
	spin $(DEFS) -t -p -g -l preempt.pml

clean:
	rm -f pan.* *.trail pan *.tmp

.PHONY: run trail clean
