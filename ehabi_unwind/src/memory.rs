//! Memory access of the unwinder.
//!
//! The decoders read the tables and the stack through [`Memory`], so that
//! they can be tested on the host with a fake memory.

/// Read 32-bit words of the target (little endian).
pub trait Memory {
    /// Read the word at `addr`, or `None` if it cannot be read.
    fn read_u32(&self, addr: u32) -> Option<u32>;
}

/// The memory of the running system.
#[cfg(all(target_arch = "arm", target_os = "none"))]
pub struct RawMemory;

#[cfg(all(target_arch = "arm", target_os = "none"))]
impl Memory for RawMemory {
    #[inline]
    fn read_u32(&self, addr: u32) -> Option<u32> {
        if addr & 3 != 0 || addr == 0 {
            return None;
        }
        Some(unsafe { core::ptr::read(addr as usize as *const u32) })
    }
}

/// Decode a `prel31` value at `addr`: a 31-bit signed offset from `addr`.
#[inline]
pub fn prel31(addr: u32, word: u32) -> u32 {
    let offset = ((word << 1) as i32) >> 1;
    addr.wrapping_add(offset as u32)
}

#[cfg(test)]
pub(crate) mod test {
    use super::Memory;

    extern crate std;
    use std::collections::BTreeMap;

    /// A fake memory for tests.
    #[derive(Default)]
    pub struct FakeMemory {
        pub words: BTreeMap<u32, u32>,
    }

    impl FakeMemory {
        pub fn write(&mut self, addr: u32, word: u32) {
            self.words.insert(addr, word);
        }

        pub fn write_words(&mut self, addr: u32, words: &[u32]) {
            for (i, w) in words.iter().enumerate() {
                self.write(addr + 4 * i as u32, *w);
            }
        }
    }

    impl Memory for FakeMemory {
        fn read_u32(&self, addr: u32) -> Option<u32> {
            self.words.get(&addr).copied()
        }
    }

    #[test]
    fn test_prel31() {
        assert_eq!(super::prel31(0x1000, 0x10), 0x1010);
        // -0x10
        assert_eq!(super::prel31(0x1000, 0x7fff_fff0), 0x0ff0);
        // Bit 31 is ignored.
        assert_eq!(super::prel31(0x1000, 0x8000_0010), 0x1010);
    }
}
