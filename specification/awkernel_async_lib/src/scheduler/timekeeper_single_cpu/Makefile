# $(DEFS): extra definitions, e.g. -DNUM_BUSY=1 -DBUG_NO_DISPATCH_ARM

pan.c: timekeeper.pml
	spin -a $(DEFS) $<

pan: pan.c
	gcc -O2 -DSAFETY -DCOLLAPSE -DMEMLIM=8000 -o $@ $<

run: pan
	rm -f *.trail
	./pan -m100000

trail:
	spin $(DEFS) -t -p -g -l timekeeper.pml

clean:
	rm -f pan.* *.trail pan *.tmp

.PHONY: run trail clean
