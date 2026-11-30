use crate::arch::ArchImpl;
use core::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

/// Default value of [`NUM_MAX_CPU`].
const DEFAULT_NUM_MAX_CPU: usize = 512;

/// Upper limit of [`NUM_MAX_CPU`].
const LIMIT_NUM_MAX_CPU: usize = 4096;

/// The maximum number of CPUs Awkernel supports.
///
/// Per-CPU data structures are statically allocated arrays of this length.
/// It is 512 by default, and can be changed at compile time through the
/// `AWKERNEL_NUM_MAX_CPU` environment variable, e.g.
/// `AWKERNEL_NUM_MAX_CPU=1 make std`, so that targets with a small amount of
/// memory do not pay for CPUs they do not have.
/// An invalid value (not a decimal number, 0, or greater than 4096) is a
/// compile error.
pub const NUM_MAX_CPU: usize = parse_num_max_cpu(option_env!("AWKERNEL_NUM_MAX_CPU"));

const fn parse_num_max_cpu(value: Option<&str>) -> usize {
    let Some(value) = value else {
        return DEFAULT_NUM_MAX_CPU;
    };

    let bytes = value.as_bytes();
    assert!(!bytes.is_empty(), "AWKERNEL_NUM_MAX_CPU must not be empty");

    let mut n = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        assert!(
            b.is_ascii_digit(),
            "AWKERNEL_NUM_MAX_CPU must be a decimal number"
        );
        n = n * 10 + (b - b'0') as usize;
        assert!(
            n <= LIMIT_NUM_MAX_CPU,
            "AWKERNEL_NUM_MAX_CPU must not exceed 4096"
        );
        i += 1;
    }

    assert!(n > 0, "AWKERNEL_NUM_MAX_CPU must be greater than 0");

    n
}

/// Number of 64-bit words needed to represent a set of `NUM_MAX_CPU` CPUs.
pub const CPU_SET_WORDS: usize = NUM_MAX_CPU.div_ceil(64);

static NUM_CPU: AtomicUsize = AtomicUsize::new(0);

/// A set of CPU cores, represented as a bitmask supporting up to `NUM_MAX_CPU`
/// CPUs. This is the affinity mask type of the `affinity_btree_queue` crate,
/// so schedulers can pass it to the run queue without conversion. All
/// constructors are `const fn`; build sets with the chainable builder, e.g.
/// `CpuSet::empty().with(1).with(2)`.
pub type CpuSet = affinity_btree_queue::CpuMask<CPU_SET_WORDS>;

/// Return the ID of the first worker CPU.
///
/// With two or more CPUs, CPU 0 is the primary core dedicated to time keeping
/// and waking workers up, and tasks run on the worker cores `1..num_cpus`.
/// With a single CPU, CPU 0 is both the primary core and the only worker.
#[inline(always)]
pub const fn first_worker(num_cpus: usize) -> usize {
    if num_cpus <= 1 {
        0
    } else {
        1
    }
}

/// Return the range of the worker CPU IDs (`first_worker(num_cpus)..num_cpus`).
#[inline(always)]
pub const fn worker_range(num_cpus: usize) -> core::ops::Range<usize> {
    first_worker(num_cpus)..num_cpus
}

/// Return `true` if `cpu_id` is a worker CPU.
#[inline(always)]
pub const fn is_worker(cpu_id: usize, num_cpus: usize) -> bool {
    first_worker(num_cpus) <= cpu_id && cpu_id < num_cpus
}

/// Return a new set keeping only the worker CPUs of `set`.
/// See [`first_worker`] for the definition of the worker CPUs.
pub const fn masked_workers(set: CpuSet, num_cpus: usize) -> CpuSet {
    let set = set.masked_below(num_cpus);
    if first_worker(num_cpus) == 0 {
        set
    } else {
        set.without(0)
    }
}

/// Return the set of all worker CPUs.
/// See [`first_worker`] for the definition of the worker CPUs.
pub const fn all_workers(num_cpus: usize) -> CpuSet {
    masked_workers(CpuSet::all(), num_cpus)
}

/// Return the set of all worker CPUs of the running system.
#[inline(always)]
pub fn worker_cpus() -> CpuSet {
    all_workers(num_cpu())
}

#[cfg(feature = "std")]
mod sleep_cpu_std;

#[cfg(feature = "std")]
use sleep_cpu_std::SleepCpuStd as SleepCpuImpl;

#[cfg(not(feature = "std"))]
mod sleep_cpu_no_std;

#[cfg(not(feature = "std"))]
use sleep_cpu_no_std::SleepCpuNoStd as SleepCpuImpl;

static SLEEP_CPU_IMPL: SleepCpuImpl = SleepCpuImpl;

pub trait CPU {
    /// CPU ID returns the ID of the CPU.
    /// The ID is unique for each CPU and starts from 0 to `num_cpu() - 1`.
    fn cpu_id() -> usize;

    /// Raw CPU ID returns the ID of the CPU without any modification.
    fn raw_cpu_id() -> usize;
}

#[inline(always)]
pub fn cpu_id() -> usize {
    ArchImpl::cpu_id()
}

#[inline(always)]
pub fn raw_cpu_id() -> usize {
    ArchImpl::raw_cpu_id()
}

/// # Safety
///
/// This function must be called during the kernel initialization.
pub unsafe fn set_num_cpu(num_cpu: usize) {
    NUM_CPU.store(num_cpu, Ordering::Relaxed);
}

#[inline(always)]
pub fn num_cpu() -> usize {
    NUM_CPU.load(Ordering::Relaxed)
}

/// Return `true` if the system runs on a single CPU.
///
/// With a single CPU, CPU 0 is both the primary core and the only worker
/// (see [`first_worker`]), and time keeping is driven by timer interrupts
/// instead of the dedicated primary core.
#[inline(always)]
pub fn is_single_cpu() -> bool {
    num_cpu() == 1
}

/// Verify the CPU count invariant during kernel initialization.
///
/// With two or more CPUs, Awkernel reserves CPU 0 as the primary core and
/// runs tasks on the worker cores `1..num_cpu()`. With a single CPU, CPU 0 is
/// both the primary core and the only worker. This panics if there is no CPU
/// or `num_cpu()` exceeds [`NUM_MAX_CPU`].
///
/// Must be called on the primary CPU after [`set_num_cpu`].
pub fn sanity_check() {
    let n = num_cpu();
    assert!(
        n <= NUM_MAX_CPU,
        "num_cpu() = {n} exceeds NUM_MAX_CPU = {NUM_MAX_CPU}; rebuild with a larger AWKERNEL_NUM_MAX_CPU"
    );
    assert!(
        n >= 1,
        "Awkernel requires at least 1 CPU, but num_cpu() = 0"
    );

    if n == 1 {
        log::info!(
            "cpu: 1 CPU available (single-CPU mode: CPU 0 is the primary core and the worker)."
        );
    } else {
        log::info!("cpu: {n} CPUs available ({} worker cores).", n - 1);
    }
}

pub trait SleepCpu {
    /// Sleep current CPU.
    fn sleep(&self, timeout: Option<Duration>);

    /// Wake up the CPU.
    ///
    /// If the CPU is already awake, return `false`.
    /// Otherwise, return `true`.
    fn wake_up(cpu_id: usize) -> bool;
}

/// Sleep the current CPU.
#[inline(always)]
pub fn sleep_cpu(timeout: Option<Duration>) {
    SLEEP_CPU_IMPL.sleep(timeout);
}

/// Wake up the CPU with the given `cpu_id`.
///
/// If the CPU is already awake, return `false`.
/// Otherwise, return `true`.
#[inline(always)]
pub fn wake_cpu(cpu_id: usize) -> bool {
    SleepCpuImpl::wake_up(cpu_id)
}

/// Initialize sleep.
/// After calling this, `sleep_cpu()` and `wake_cpu()` will be available.
///
/// # Safety
///
/// This function must be called once during kernel initialization.
pub unsafe fn init_sleep() {
    #[cfg(not(feature = "std"))]
    sleep_cpu_no_std::init();
}

/// Wait until `init_sleep()` is called.
pub fn wait_init_sleep() {
    #[cfg(not(feature = "std"))]
    sleep_cpu_no_std::wait_init();
}

#[allow(dead_code)] // temporary for RV64
#[cfg(not(feature = "std"))]
pub(crate) fn reset_wakeup_timer() {
    sleep_cpu_no_std::reset_wakeup_timer();
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// Collect the CPUs contained in `set`, in ascending order.
    fn cpus(set: CpuSet) -> Vec<usize> {
        set.iter().collect()
    }

    #[test]
    fn single_cpu_is_worker() {
        // Only CPU 0 exists, so it is both the primary and the only worker.
        assert_eq!(cpus(all_workers(1)), [0]);
        assert_eq!(first_worker(1), 0);
        assert_eq!(worker_range(1), 0..1);
        assert!(is_worker(0, 1));
        assert!(!is_worker(1, 1));

        let s = CpuSet::empty().with(0);
        assert_eq!(cpus(masked_workers(s, 1)), [0]);
    }

    #[test]
    fn worker_range_matches_all_workers() {
        for n in [1, 2, 4, 64, 65, 128] {
            if n > NUM_MAX_CPU {
                continue;
            }
            assert_eq!(cpus(all_workers(n)), worker_range(n).collect::<Vec<_>>());
            for cpu in 0..n {
                assert_eq!(is_worker(cpu, n), all_workers(n).contains(cpu));
            }
        }
    }

    #[test]
    fn all_workers_excludes_cpu0_and_sizes() {
        // 64 and 65 are around the first word boundary, and 128 is two full
        // words. Sizes exceeding `NUM_MAX_CPU` (configurable at compile time)
        // are skipped.
        for n in [2, 4, 64, 65, 128] {
            if n > NUM_MAX_CPU {
                continue;
            }

            // CPU 0 is never a worker with two or more CPUs.
            assert_eq!(cpus(all_workers(n)), (1..n).collect::<Vec<_>>());
        }
    }

    #[test]
    fn all_workers_iter_is_ascending_across_words() {
        if NUM_MAX_CPU < 65 {
            return;
        }

        // The 63 -> 64 transition crosses the first word boundary.
        let v = cpus(all_workers(65));
        assert_eq!(v.first(), Some(&1));
        assert_eq!(v.last(), Some(&64));
        assert!(
            v.windows(2).all(|w| w[0] < w[1]),
            "must be strictly ascending"
        );
    }

    #[test]
    fn masked_workers_normalizes() {
        if NUM_MAX_CPU >= 4 {
            // CPU 0 is stripped even when explicitly present.
            let s = CpuSet::empty().with(0).with(1).with(2);
            assert_eq!(cpus(masked_workers(s, 4)), [1, 2]);
        }

        if NUM_MAX_CPU > 100 {
            // Out-of-range CPUs are trimmed.
            let s = CpuSet::empty().with(1).with(100);
            assert_eq!(cpus(masked_workers(s, 4)), [1]);

            // Around a word boundary: with num_cpus=65, valid CPUs are 0..=64,
            // so CPU 65 is out of range and dropped.
            let s = CpuSet::empty().with(64).with(65);
            assert_eq!(cpus(masked_workers(s, 65)), [64]);
        }
    }

    #[test]
    fn num_max_cpu_parser() {
        assert_eq!(parse_num_max_cpu(None), DEFAULT_NUM_MAX_CPU);
        assert_eq!(parse_num_max_cpu(Some("1")), 1);
        assert_eq!(parse_num_max_cpu(Some("96")), 96);
        assert_eq!(parse_num_max_cpu(Some("4096")), LIMIT_NUM_MAX_CPU);
    }

    #[test]
    fn cpu_set_covers_num_max_cpu() {
        // `CPU_SET_WORDS` must not be 0 even if `NUM_MAX_CPU` is less than 64.
        assert!(CPU_SET_WORDS >= 1);
        assert!(CPU_SET_WORDS * 64 >= NUM_MAX_CPU);
    }

    #[test]
    fn masked_workers_is_idempotent_on_valid_sets() {
        // An already-normalized set is a fixed point. This is the invariant
        // `edf::wake_task` relies on (`masked_workers(s, n) != s`
        // is false for a valid set).
        for n in [1, 2, 64] {
            if n > NUM_MAX_CPU {
                continue;
            }
            let s = all_workers(n);
            assert_eq!(masked_workers(s, n), s);
        }

        if NUM_MAX_CPU >= 4 {
            let s = CpuSet::empty().with(1).with(2);
            assert_eq!(masked_workers(s, 4), s);
        }
    }
}
