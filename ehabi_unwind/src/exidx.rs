//! The exception index table (`.ARM.exidx`, ARM EHABI §6).
//!
//! Each entry is two words sorted by the function address:
//!
//! 1. `prel31` to the start of the function, and
//! 2. `EXIDX_CANTUNWIND` (1), the compact model inline (bit 31 set), or
//!    `prel31` to the entry of the exception handling table (`.ARM.extab`).

use crate::{memory::prel31, memory::Memory, opcodes::OpcodeStream};

/// The function must not be unwound.
pub const EXIDX_CANTUNWIND: u32 = 1;

/// How to unwind a frame of a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Personality {
    /// The compact model with a personality routine index (0, 1, or 2) of
    /// `__aeabi_unwind_cpp_prN`. `ehtp` is the address of the word that
    /// contains the index and the first instructions.
    Compact { index: u8, ehtp: u32 },
    /// The generic model with the address of a personality routine (with the
    /// Thumb bit). `ehtp` is the address of the word that contains the
    /// `prel31` to the personality routine. The unwind instructions and the
    /// LSDA follow it.
    Generic { routine: u32, ehtp: u32 },
}

impl Personality {
    /// The address of the entry of the exception handling table.
    pub fn ehtp(&self) -> u32 {
        match self {
            Personality::Compact { ehtp, .. } | Personality::Generic { ehtp, .. } => *ehtp,
        }
    }

    /// The unwind instructions.
    pub fn opcodes(&self, mem: &impl Memory) -> Option<OpcodeStream> {
        match *self {
            Personality::Compact { index: 0, ehtp } => {
                Some(OpcodeStream::short(mem.read_u32(ehtp)?))
            }
            Personality::Compact { index: 1 | 2, ehtp } => {
                Some(OpcodeStream::long(mem.read_u32(ehtp)?, ehtp))
            }
            Personality::Compact { .. } => None,
            Personality::Generic { ehtp, .. } => {
                let addr = ehtp.wrapping_add(4);
                Some(OpcodeStream::generic(mem.read_u32(addr)?, addr))
            }
        }
    }

    /// The language specific data area of the generic model, which follows
    /// the unwind instructions.
    pub fn lsda(&self, mem: &impl Memory) -> Option<u32> {
        match self {
            Personality::Generic { .. } => Some(self.opcodes(mem)?.end()),
            Personality::Compact { .. } => None,
        }
    }
}

/// An entry of the exception index table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The start of the function (with the Thumb bit for a Thumb function).
    pub fn_start: u32,
    /// `None` if the function must not be unwound.
    pub personality: Option<Personality>,
}

/// The start of the function of the `index`-th entry.
fn fn_start(mem: &impl Memory, table: u32, index: u32) -> Option<u32> {
    let addr = table.wrapping_add(index * 8);
    Some(prel31(addr, mem.read_u32(addr)?))
}

/// Find the entry of the function that contains `addr`, by binary search of
/// the table in `[start, end)`. The Thumb bit is ignored.
///
/// Returns `None` if `addr` is before the first function, or the table
/// cannot be read. The end of the last function is not recorded, so an
/// address after the last function is regarded as in it.
pub fn find(mem: &impl Memory, start: u32, end: u32, addr: u32) -> Option<Entry> {
    let addr = addr & !1;
    let num = end.wrapping_sub(start) / 8;
    if num == 0 {
        return None;
    }

    // The number of entries whose function starts at or before `addr`.
    let (mut lo, mut hi) = (0, num);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if fn_start(mem, start, mid)? & !1 <= addr {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }

    if lo == 0 {
        return None;
    }

    let index = lo - 1;
    let entry = start.wrapping_add(index * 8);
    let fn_start = fn_start(mem, start, index)?;
    let content_addr = entry.wrapping_add(4);
    let content = mem.read_u32(content_addr)?;

    let personality = if content == EXIDX_CANTUNWIND {
        None
    } else if content & 0x8000_0000 != 0 {
        // The compact model inline. Only `__aeabi_unwind_cpp_pr0` fits.
        Some(Personality::Compact {
            index: ((content >> 24) & 0x0f) as u8,
            ehtp: content_addr,
        })
    } else {
        let ehtp = prel31(content_addr, content);
        let word = mem.read_u32(ehtp)?;
        if word & 0x8000_0000 != 0 {
            Some(Personality::Compact {
                index: ((word >> 24) & 0x0f) as u8,
                ehtp,
            })
        } else {
            Some(Personality::Generic {
                routine: prel31(ehtp, word),
                ehtp,
            })
        }
    };

    Some(Entry {
        fn_start,
        personality,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::test::FakeMemory;

    /// Encode `target` as `prel31` at `addr`.
    fn prel31_of(addr: u32, target: u32) -> u32 {
        target.wrapping_sub(addr) & 0x7fff_ffff
    }

    /// A table of three functions at 0x1000 (inline pr0), 0x1100 (extab,
    /// generic), and 0x1200 (cannot unwind).
    fn table() -> (FakeMemory, u32, u32) {
        let mut mem = FakeMemory::default();
        let start = 0x8000;

        mem.write(start, prel31_of(start, 0x1001));
        mem.write(start + 4, 0x80ab_b0b0);

        mem.write(start + 8, prel31_of(start + 8, 0x1101));
        mem.write(start + 12, prel31_of(start + 12, 0x9000));

        mem.write(start + 16, prel31_of(start + 16, 0x1201));
        mem.write(start + 20, EXIDX_CANTUNWIND);

        // extab at 0x9000: personality routine at 0x2001, 0 additional words,
        // and the LSDA at 0x9008.
        mem.write(0x9000, prel31_of(0x9000, 0x2001));
        mem.write(0x9004, 0x00ab_b0b0);

        (mem, start, start + 24)
    }

    #[test]
    fn test_find() {
        let (mem, start, end) = table();

        assert_eq!(find(&mem, start, end, 0x0fff), None);

        let e = find(&mem, start, end, 0x1000).unwrap();
        assert_eq!(e.fn_start, 0x1001);
        assert_eq!(
            e.personality,
            Some(Personality::Compact {
                index: 0,
                ehtp: start + 4
            })
        );
        assert_eq!(find(&mem, start, end, 0x10ff).unwrap().fn_start, 0x1001);

        let e = find(&mem, start, end, 0x1150).unwrap();
        assert_eq!(e.fn_start, 0x1101);
        let p = e.personality.unwrap();
        assert_eq!(
            p,
            Personality::Generic {
                routine: 0x2001,
                ehtp: 0x9000
            }
        );
        assert_eq!(p.lsda(&mem), Some(0x9008));

        let e = find(&mem, start, end, 0x1201).unwrap();
        assert_eq!(e.fn_start, 0x1201);
        assert_eq!(e.personality, None);

        // After the last function.
        assert_eq!(find(&mem, start, end, 0x9999).unwrap().fn_start, 0x1201);

        // Empty table.
        assert_eq!(find(&mem, start, start, 0x1000), None);
    }

    #[test]
    fn test_find_many() {
        let mut mem = FakeMemory::default();
        let start = 0x8000;
        let n = 37;
        for i in 0..n {
            let addr = start + 8 * i;
            mem.write(addr, prel31_of(addr, 0x1000 + 0x10 * i + 1));
            mem.write(addr + 4, EXIDX_CANTUNWIND);
        }
        let end = start + 8 * n;

        for i in 0..n {
            for off in [0, 1, 0xe, 0xf] {
                let e = find(&mem, start, end, 0x1000 + 0x10 * i + off).unwrap();
                assert_eq!(e.fn_start, 0x1000 + 0x10 * i + 1);
            }
        }
        assert_eq!(find(&mem, start, end, 0xfff), None);
    }

    #[test]
    fn test_extab_compact() {
        let mut mem = FakeMemory::default();
        let start = 0x8000;
        mem.write(start, prel31_of(start, 0x1001));
        mem.write(start + 4, prel31_of(start + 4, 0x9000));
        // pr1 in extab with 1 additional word.
        mem.write(0x9000, 0x8101_abb0);
        mem.write(0x9004, 0xb0b0_b0b0);

        let e = find(&mem, start, start + 8, 0x1010).unwrap();
        let p = e.personality.unwrap();
        assert_eq!(
            p,
            Personality::Compact {
                index: 1,
                ehtp: 0x9000
            }
        );
        assert_eq!(p.opcodes(&mem).unwrap().end(), 0x9008);
        assert_eq!(p.lsda(&mem), None);
    }
}
