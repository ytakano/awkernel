//! Interpreter of the unwind instructions (ARM EHABI §10.3).
//!
//! The instructions are a byte sequence packed into 32-bit words, most
//! significant byte first. They restore the registers of the caller from
//! the stack, starting with the virtual stack pointer (vsp) = r13.

use crate::{
    memory::Memory,
    vrs::{Vrs, LR, PC, SP},
};

/// An error of unwinding a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnwindError {
    /// "Refuse to unwind" (`0x8000`).
    Refuse,
    /// A spare or reserved instruction.
    Spare(u8),
    /// An unsupported instruction (e.g. iWMMXt, or VFP registers beyond d15).
    Unsupported(u8),
    /// The instructions or the stack cannot be read.
    Memory,
}

/// A stream of unwind instructions.
#[derive(Debug, Clone, Copy)]
pub struct OpcodeStream {
    /// The current word, whose most significant byte is the next instruction.
    data: u32,
    /// The bytes left in `data`.
    bytes_left: u8,
    /// The words left after `data`.
    words_left: u8,
    /// The address of the next word.
    next: u32,
}

impl OpcodeStream {
    /// Three instructions in bits 23-0 of `word`, with no additional word.
    /// This is the compact model of `__aeabi_unwind_cpp_pr0` (Su16).
    pub fn short(word: u32) -> Self {
        Self {
            data: word << 8,
            bytes_left: 3,
            words_left: 0,
            next: 0,
        }
    }

    /// The compact model of `__aeabi_unwind_cpp_pr1` and `pr2` (Lu16, Lu32).
    /// `word` at `addr` has the number of additional words in bits 23-16,
    /// and two instructions in bits 15-0.
    pub fn long(word: u32, addr: u32) -> Self {
        Self {
            data: word << 16,
            bytes_left: 2,
            words_left: ((word >> 16) & 0xff) as u8,
            next: addr.wrapping_add(4),
        }
    }

    /// The generic model. `word` at `addr` (following the address of the
    /// personality routine) has the number of additional words in bits 31-24,
    /// and three instructions in bits 23-0.
    pub fn generic(word: u32, addr: u32) -> Self {
        Self {
            data: word << 8,
            bytes_left: 3,
            words_left: (word >> 24) as u8,
            next: addr.wrapping_add(4),
        }
    }

    /// The address right after the instructions, which is the language
    /// specific data area (LSDA) in the generic model.
    pub fn end(&self) -> u32 {
        self.next.wrapping_add(4 * self.words_left as u32)
    }

    fn next_byte(&mut self, mem: &impl Memory) -> Result<Option<u8>, UnwindError> {
        if self.bytes_left == 0 {
            if self.words_left == 0 {
                return Ok(None);
            }
            self.data = mem.read_u32(self.next).ok_or(UnwindError::Memory)?;
            self.next = self.next.wrapping_add(4);
            self.words_left -= 1;
            self.bytes_left = 4;
        }

        let byte = (self.data >> 24) as u8;
        self.data <<= 8;
        self.bytes_left -= 1;
        Ok(Some(byte))
    }

    /// The operand of an instruction. The end of the stream is an error.
    fn operand(&mut self, mem: &impl Memory, op: u8) -> Result<u8, UnwindError> {
        self.next_byte(mem)?.ok_or(UnwindError::Spare(op))
    }
}

/// Pop the core registers in `mask` (bit n is rn) from vsp.
fn pop_core(vrs: &mut Vrs, mem: &impl Memory, mask: u16) -> Result<bool, UnwindError> {
    let mut addr = vrs.core[SP];
    let mut new_sp = None;
    let mut set_pc = false;

    for (i, reg) in vrs.core.iter_mut().enumerate() {
        if mask & (1 << i) != 0 {
            let value = mem.read_u32(addr).ok_or(UnwindError::Memory)?;
            addr = addr.wrapping_add(4);
            if i == SP {
                new_sp = Some(value);
            } else {
                *reg = value;
                set_pc |= i == PC;
            }
        }
    }

    // If r13 is popped, its value becomes vsp.
    vrs.core[SP] = new_sp.unwrap_or(addr);
    Ok(set_pc)
}

/// Pop `count` VFP registers from `d[start]`. `fstmx` is for the registers
/// saved by FSTMFDX, which have a padding word.
fn pop_vfp(
    vrs: &mut Vrs,
    mem: &impl Memory,
    op: u8,
    start: usize,
    count: usize,
    fstmx: bool,
) -> Result<(), UnwindError> {
    if start + count > vrs.vfp.len() {
        return Err(UnwindError::Unsupported(op));
    }

    let mut addr = vrs.core[SP];
    for reg in &mut vrs.vfp[start..start + count] {
        let lo = mem.read_u32(addr).ok_or(UnwindError::Memory)? as u64;
        let hi = mem
            .read_u32(addr.wrapping_add(4))
            .ok_or(UnwindError::Memory)? as u64;
        *reg = lo | (hi << 32);
        addr = addr.wrapping_add(8);
    }

    if fstmx {
        addr = addr.wrapping_add(4);
    }

    vrs.core[SP] = addr;
    Ok(())
}

/// Execute the unwind instructions of a frame, and restore the registers of
/// the caller in `vrs`. If the instructions do not set r15, r14 is copied to
/// r15 (the return address).
pub fn execute(
    vrs: &mut Vrs,
    mem: &impl Memory,
    stream: &mut OpcodeStream,
) -> Result<(), UnwindError> {
    let mut set_pc = false;

    while let Some(op) = stream.next_byte(mem)? {
        match op {
            // 00xxxxxx: vsp = vsp + (xxxxxx << 2) + 4
            0x00..=0x3f => {
                vrs.core[SP] = vrs.core[SP].wrapping_add(((op as u32 & 0x3f) << 2) + 4);
            }
            // 01xxxxxx: vsp = vsp - (xxxxxx << 2) - 4
            0x40..=0x7f => {
                vrs.core[SP] = vrs.core[SP].wrapping_sub(((op as u32 & 0x3f) << 2) + 4);
            }
            // 1000iiii iiiiiiii: pop r4-r15 under the mask
            0x80..=0x8f => {
                let op2 = stream.operand(mem, op)?;
                let mask = (((op as u16 & 0x0f) << 8) | op2 as u16) << 4;
                if mask == 0 {
                    return Err(UnwindError::Refuse);
                }
                set_pc |= pop_core(vrs, mem, mask)?;
            }
            // 1001nnnn: vsp = r[nnnn] (r13 and r15 are reserved)
            0x90..=0x9f => {
                let r = (op & 0x0f) as usize;
                if r == SP || r == PC {
                    return Err(UnwindError::Spare(op));
                }
                vrs.core[SP] = vrs.core[r];
            }
            // 10100nnn: pop r4-r[4+nnn]
            // 10101nnn: pop r4-r[4+nnn], r14
            0xa0..=0xaf => {
                let n = (op & 0x07) as u16;
                let mut mask = ((1 << (n + 1)) - 1) << 4;
                if op & 0x08 != 0 {
                    mask |= 1 << LR;
                }
                set_pc |= pop_core(vrs, mem, mask)?;
            }
            // 10110000: finish
            0xb0 => break,
            // 10110001 0000iiii: pop r0-r3 under the mask
            0xb1 => {
                let op2 = stream.operand(mem, op)?;
                if op2 == 0 || op2 & 0xf0 != 0 {
                    return Err(UnwindError::Spare(op));
                }
                pop_core(vrs, mem, op2 as u16)?;
            }
            // 10110010 uleb128: vsp = vsp + 0x204 + (uleb128 << 2)
            0xb2 => {
                let mut value: u32 = 0;
                let mut shift = 0;
                loop {
                    let byte = stream.operand(mem, op)?;
                    if shift >= 32 {
                        return Err(UnwindError::Spare(op));
                    }
                    value |= ((byte & 0x7f) as u32) << shift;
                    shift += 7;
                    if byte & 0x80 == 0 {
                        break;
                    }
                }
                vrs.core[SP] = vrs.core[SP].wrapping_add(0x204).wrapping_add(value << 2);
            }
            // 10110011 sssscccc: pop d[ssss]-d[ssss+cccc] saved by FSTMFDX
            0xb3 => {
                let op2 = stream.operand(mem, op)?;
                let start = (op2 >> 4) as usize;
                let count = (op2 & 0x0f) as usize + 1;
                pop_vfp(vrs, mem, op, start, count, true)?;
            }
            // 101101nn: spare
            0xb4..=0xb7 => return Err(UnwindError::Spare(op)),
            // 10111nnn: pop d8-d[8+nnn] saved by FSTMFDX
            0xb8..=0xbf => {
                pop_vfp(vrs, mem, op, 8, (op & 0x07) as usize + 1, true)?;
            }
            // 11000nnn: iWMMXt
            0xc0..=0xc7 => return Err(UnwindError::Unsupported(op)),
            // 11001000 sssscccc: pop d[16+ssss]-d[16+ssss+cccc] saved by VPUSH
            0xc8 => {
                let op2 = stream.operand(mem, op)?;
                let start = 16 + (op2 >> 4) as usize;
                let count = (op2 & 0x0f) as usize + 1;
                pop_vfp(vrs, mem, op, start, count, false)?;
            }
            // 11001001 sssscccc: pop d[ssss]-d[ssss+cccc] saved by VPUSH
            0xc9 => {
                let op2 = stream.operand(mem, op)?;
                let start = (op2 >> 4) as usize;
                let count = (op2 & 0x0f) as usize + 1;
                pop_vfp(vrs, mem, op, start, count, false)?;
            }
            // 11001yyy: spare
            0xca..=0xcf => return Err(UnwindError::Spare(op)),
            // 11010nnn: pop d8-d[8+nnn] saved by VPUSH
            0xd0..=0xd7 => {
                pop_vfp(vrs, mem, op, 8, (op & 0x07) as usize + 1, false)?;
            }
            // 11xxxyyy: spare
            _ => return Err(UnwindError::Spare(op)),
        }
    }

    if !set_pc {
        vrs.core[PC] = vrs.core[LR];
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::test::FakeMemory;

    fn vrs_with_sp(sp: u32) -> Vrs {
        let mut vrs = Vrs::default();
        vrs.core[SP] = sp;
        vrs.core[LR] = 0xdead_0001;
        vrs
    }

    #[test]
    fn test_vsp_add_sub() {
        let mem = FakeMemory::default();

        // vsp += 0x10; vsp -= 4; finish
        let mut vrs = vrs_with_sp(0x1000);
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0x03_40_b0)).unwrap();
        assert_eq!(vrs.core[SP], 0x100c);
        assert_eq!(vrs.core[PC], 0xdead_0001);
    }

    #[test]
    fn test_pop_r4_r7_lr() {
        // A typical Thumb prologue: push {r4-r7, lr}
        // Unwind: pop {r4-r7, r14} (0xab); finish (0xb0, 0xb0)
        let mut mem = FakeMemory::default();
        mem.write_words(0x2000, &[4, 5, 6, 7, 0x0800_1235]);

        let mut vrs = vrs_with_sp(0x2000);
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0xab_b0_b0)).unwrap();
        assert_eq!(&vrs.core[4..8], &[4, 5, 6, 7]);
        assert_eq!(vrs.core[LR], 0x0800_1235);
        assert_eq!(vrs.core[PC], 0x0800_1235);
        assert_eq!(vrs.core[SP], 0x2014);
    }

    #[test]
    fn test_frame_pointer_and_mask() {
        // vsp = r7; pop {r7, lr} under the mask (r7 = bit 3, r14 = bit 10)
        let mut mem = FakeMemory::default();
        mem.write_words(0x3000, &[0x3100, 0x0800_2001]);

        let mut vrs = vrs_with_sp(0x2000);
        vrs.core[7] = 0x3000;

        // 0x97: vsp = r7
        // 0x84 0x08: mask = 0x408 -> r7 (bit 3 + 4) and r14 (bit 10 + 4)
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0x97_84_08)).unwrap();
        assert_eq!(vrs.core[7], 0x3100);
        assert_eq!(vrs.core[PC], 0x0800_2001);
        assert_eq!(vrs.core[SP], 0x3008);
    }

    #[test]
    fn test_pop_pc_and_sp() {
        // pop {r13, r15}: r13 becomes vsp.
        let mut mem = FakeMemory::default();
        mem.write_words(0x2000, &[0x5000, 0x0800_3001]);

        let mut vrs = vrs_with_sp(0x2000);
        // mask = 0xa00 -> r13 (bit 9 + 4), r15 (bit 11 + 4)
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0x8a_00_b0)).unwrap();
        assert_eq!(vrs.core[SP], 0x5000);
        assert_eq!(vrs.core[PC], 0x0800_3001);
        // r14 is not copied to r15, because r15 is popped.
        assert_eq!(vrs.core[LR], 0xdead_0001);
    }

    #[test]
    fn test_refuse() {
        let mem = FakeMemory::default();
        let mut vrs = vrs_with_sp(0x1000);
        assert_eq!(
            execute(&mut vrs, &mem, &mut OpcodeStream::short(0x80_00_b0)),
            Err(UnwindError::Refuse)
        );
    }

    #[test]
    fn test_vpush_d8_d15() {
        // vpush {d8-d9}; push {r4, lr}
        // Unwind: pop {r4, r14} (0xa8); pop d8-d9 (0xd1)
        let mut mem = FakeMemory::default();
        mem.write_words(0x2000, &[4, 0x0800_4001, 0x1111, 0x2222, 0x3333, 0x4444]);

        let mut vrs = vrs_with_sp(0x2000);
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0xa8_d1_b0)).unwrap();
        assert_eq!(vrs.core[4], 4);
        assert_eq!(vrs.core[PC], 0x0800_4001);
        assert_eq!(vrs.vfp[8], 0x2222_0000_1111);
        assert_eq!(vrs.vfp[9], 0x4444_0000_3333);
        assert_eq!(vrs.core[SP], 0x2018);

        // 0xc9 0x89: pop d8-d17 is beyond d15.
        let mut vrs = vrs_with_sp(0x2000);
        assert_eq!(
            execute(&mut vrs, &mem, &mut OpcodeStream::short(0xc9_89_b0)),
            Err(UnwindError::Unsupported(0xc9))
        );
    }

    #[test]
    fn test_fstmx_padding() {
        // pop d8 saved by FSTMFDX (0xb8): 8 bytes + a padding word.
        let mut mem = FakeMemory::default();
        mem.write_words(0x2000, &[1, 2, 0]);

        let mut vrs = vrs_with_sp(0x2000);
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0xb8_b0_b0)).unwrap();
        assert_eq!(vrs.vfp[8], 0x2_0000_0001);
        assert_eq!(vrs.core[SP], 0x200c);
    }

    #[test]
    fn test_uleb128_add() {
        // vsp += 0x204 + (0x81 0x01 = 129 << 2)
        let mem = FakeMemory::default();
        let mut vrs = vrs_with_sp(0x1000);
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0xb2_81_01)).unwrap();
        assert_eq!(vrs.core[SP], 0x1000 + 0x204 + (129 << 2));
    }

    #[test]
    fn test_pop_r0_r3() {
        let mut mem = FakeMemory::default();
        mem.write_words(0x2000, &[10, 12]);

        let mut vrs = vrs_with_sp(0x2000);
        // 0xb1 0x05: pop {r0, r2}
        execute(&mut vrs, &mem, &mut OpcodeStream::short(0xb1_05_b0)).unwrap();
        assert_eq!(vrs.core[0], 10);
        assert_eq!(vrs.core[2], 12);
        assert_eq!(vrs.core[SP], 0x2008);
    }

    #[test]
    fn test_long_and_generic_streams() {
        let mut mem = FakeMemory::default();

        // Long (pr1): 1 additional word.
        // word0 = 0x81_01_ab_b0 (bits 23-16 = 1), word1 = 0x01_b0_b0_b0
        mem.write_words(0x4000, &[0x8101_abb0, 0x01b0_b0b0]);
        mem.write_words(0x2000, &[4, 5, 6, 7, 0x0800_5001]);
        let mut vrs = vrs_with_sp(0x2000);
        let mut stream = OpcodeStream::long(0x8101_abb0, 0x4000);
        assert_eq!(stream.end(), 0x4008);
        execute(&mut vrs, &mem, &mut stream).unwrap();
        // pop {r4-r7, lr} then finish: the trailing 0x01 is not executed.
        assert_eq!(vrs.core[PC], 0x0800_5001);
        assert_eq!(vrs.core[SP], 0x2014);

        // Generic: 1 additional word, the LSDA follows.
        // word = 0x01_02_ab_b0: vsp += 12; pop {r4-r7, lr}; finish
        mem.write_words(0x5000, &[0x0102_abb0, 0xb0b0_b0b0]);
        mem.write_words(0x3000, &[0, 0, 0, 4, 5, 6, 7, 0x0800_6001]);
        let mut vrs = vrs_with_sp(0x3000);
        let mut stream = OpcodeStream::generic(0x0102_abb0, 0x5000);
        assert_eq!(stream.end(), 0x5008);
        execute(&mut vrs, &mem, &mut stream).unwrap();
        assert_eq!(vrs.core[PC], 0x0800_6001);
        assert_eq!(vrs.core[SP], 0x3020);
    }

    #[test]
    fn test_truncated_operand() {
        // 0x80 at the end of the stream lacks its operand.
        let mem = FakeMemory::default();
        let mut vrs = vrs_with_sp(0x1000);
        assert_eq!(
            execute(&mut vrs, &mem, &mut OpcodeStream::short(0xb0_b0_80)),
            Ok(())
        );
        let mut vrs = vrs_with_sp(0x1000);
        assert_eq!(
            execute(&mut vrs, &mem, &mut OpcodeStream::short(0x01_01_80)),
            Err(UnwindError::Spare(0x80))
        );
    }
}
