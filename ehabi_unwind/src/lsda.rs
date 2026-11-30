//! The language specific data area (LSDA) of LLVM (the GCC format).
//!
//! It is the same on ARM EHABI as with DWARF unwinding (`.gcc_except_table`):
//! a header, a call-site table, and an action table.
//!
//! References:
//! - `library/std/src/sys/personality/dwarf/eh.rs` of Rust
//! - `src/personality.rs` of the `unwinding` crate

/// What to do at a call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EHAction {
    /// Nothing to do. Continue unwinding.
    None,
    /// Run the cleanup (drops) at the landing pad, then continue unwinding.
    Cleanup(usize),
    /// The exception is caught at the landing pad (`catch_unwind`).
    Catch(usize),
    /// A filter (`UnwindAction::Terminate` of Rust). It is handled like
    /// `Catch`, except for a forced unwind.
    Filter(usize),
    /// The call site must not unwind. Terminate.
    Terminate,
}

/// An error of parsing an LSDA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LsdaError {
    /// An unsupported or invalid pointer encoding.
    Encoding(u8),
}

const DW_EH_PE_OMIT: u8 = 0xff;

const DW_EH_PE_ABSPTR: u8 = 0x00;
const DW_EH_PE_ULEB128: u8 = 0x01;
const DW_EH_PE_UDATA2: u8 = 0x02;
const DW_EH_PE_UDATA4: u8 = 0x03;
const DW_EH_PE_UDATA8: u8 = 0x04;
const DW_EH_PE_SLEB128: u8 = 0x09;
const DW_EH_PE_SDATA2: u8 = 0x0a;
const DW_EH_PE_SDATA4: u8 = 0x0b;
const DW_EH_PE_SDATA8: u8 = 0x0c;

const DW_EH_PE_PCREL: u8 = 0x10;
const DW_EH_PE_FUNCREL: u8 = 0x40;
const DW_EH_PE_ALIGNED: u8 = 0x50;

const DW_EH_PE_INDIRECT: u8 = 0x80;

/// A reader of the LSDA in memory.
struct Reader {
    ptr: *const u8,
}

impl Reader {
    unsafe fn read<T: Copy>(&mut self) -> T {
        let value = core::ptr::read_unaligned(self.ptr as *const T);
        self.ptr = self.ptr.add(core::mem::size_of::<T>());
        value
    }

    unsafe fn read_u8(&mut self) -> u8 {
        self.read::<u8>()
    }

    unsafe fn read_uleb128(&mut self) -> u64 {
        let mut result: u64 = 0;
        let mut shift = 0;
        loop {
            let byte = self.read_u8();
            if shift < 64 {
                result |= ((byte & 0x7f) as u64) << shift;
            }
            shift += 7;
            if byte & 0x80 == 0 {
                return result;
            }
        }
    }

    unsafe fn read_sleb128(&mut self) -> i64 {
        let mut result: i64 = 0;
        let mut shift = 0;
        let mut byte;
        loop {
            byte = self.read_u8();
            if shift < 64 {
                result |= ((byte & 0x7f) as i64) << shift;
            }
            shift += 7;
            if byte & 0x80 == 0 {
                break;
            }
        }
        if shift < 64 && byte & 0x40 != 0 {
            result |= -1i64 << shift;
        }
        result
    }

    /// Read a pointer encoded by `encoding`. `func_start` is the base of
    /// `DW_EH_PE_funcrel`.
    unsafe fn read_encoded(&mut self, encoding: u8, func_start: usize) -> Result<usize, LsdaError> {
        if encoding == DW_EH_PE_OMIT {
            return Err(LsdaError::Encoding(encoding));
        }

        let base = match encoding & 0x70 {
            DW_EH_PE_ABSPTR => 0,
            DW_EH_PE_PCREL => self.ptr as usize,
            DW_EH_PE_FUNCREL => func_start,
            DW_EH_PE_ALIGNED => {
                let align = core::mem::size_of::<usize>();
                let addr = self.ptr as usize;
                self.ptr = self.ptr.add(addr.next_multiple_of(align) - addr);
                0
            }
            _ => return Err(LsdaError::Encoding(encoding)),
        };

        let offset = match encoding & 0x0f {
            DW_EH_PE_ABSPTR => self.read::<usize>(),
            DW_EH_PE_ULEB128 => self.read_uleb128() as usize,
            DW_EH_PE_UDATA2 => self.read::<u16>() as usize,
            DW_EH_PE_UDATA4 => self.read::<u32>() as usize,
            DW_EH_PE_UDATA8 => self.read::<u64>() as usize,
            DW_EH_PE_SLEB128 => self.read_sleb128() as usize,
            DW_EH_PE_SDATA2 => self.read::<i16>() as usize,
            DW_EH_PE_SDATA4 => self.read::<i32>() as usize,
            DW_EH_PE_SDATA8 => self.read::<i64>() as usize,
            _ => return Err(LsdaError::Encoding(encoding)),
        };

        let mut addr = base.wrapping_add(offset);
        if encoding & DW_EH_PE_INDIRECT != 0 {
            addr = core::ptr::read_unaligned(addr as *const usize);
        }
        Ok(addr)
    }
}

/// Find the action at `ip` (an address within the call instruction).
///
/// # Safety
///
/// `lsda` must point to a valid LSDA of the function at `func_start`.
pub unsafe fn find_eh_action(
    lsda: *const u8,
    func_start: usize,
    ip: usize,
) -> Result<EHAction, LsdaError> {
    let mut reader = Reader { ptr: lsda };

    let start_encoding = reader.read_u8();
    let lpad_base = if start_encoding != DW_EH_PE_OMIT {
        reader.read_encoded(start_encoding, func_start)?
    } else {
        func_start
    };

    let ttype_encoding = reader.read_u8();
    if ttype_encoding != DW_EH_PE_OMIT {
        // The offset to the type table, which Rust does not need.
        reader.read_uleb128();
    }

    let call_site_encoding = reader.read_u8();
    let call_site_table_length = reader.read_uleb128() as usize;
    let action_table = reader.ptr.add(call_site_table_length);

    while (reader.ptr as usize) < action_table as usize {
        let cs_start = reader.read_encoded(call_site_encoding, 0)?;
        let cs_len = reader.read_encoded(call_site_encoding, 0)?;
        let cs_lpad = reader.read_encoded(call_site_encoding, 0)?;
        let cs_action = reader.read_uleb128();

        // The call-site table is sorted by cs_start.
        if ip < func_start.wrapping_add(cs_start) {
            break;
        }

        if ip < func_start.wrapping_add(cs_start).wrapping_add(cs_len) {
            if cs_lpad == 0 {
                return Ok(EHAction::None);
            }

            let lpad = lpad_base.wrapping_add(cs_lpad);
            if cs_action == 0 {
                return Ok(EHAction::Cleanup(lpad));
            }

            let mut action = Reader {
                ptr: action_table.add(cs_action as usize - 1),
            };
            let ttype_index = action.read_sleb128();
            let next_action = action.read_sleb128();

            return Ok(if next_action != 0 {
                // Two or more of cleanup, catch, and filter. Rust has no
                // exception specification, so catch all.
                EHAction::Catch(lpad)
            } else if ttype_index == 0 {
                EHAction::Cleanup(lpad)
            } else if ttype_index > 0 {
                EHAction::Catch(lpad)
            } else {
                EHAction::Filter(lpad)
            });
        }
    }

    // Not found in the call-site table: the call must not unwind.
    Ok(EHAction::Terminate)
}

#[cfg(test)]
mod tests {
    use super::*;

    extern crate std;
    use std::vec::Vec;

    fn uleb(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    /// Build an LSDA with uleb128 call sites: (start, len, lpad, action).
    fn lsda(call_sites: &[(u64, u64, u64, u64)], actions: &[u8], ttype: bool) -> Vec<u8> {
        let mut table = Vec::new();
        for &(start, len, lpad, action) in call_sites {
            uleb(start, &mut table);
            uleb(len, &mut table);
            uleb(lpad, &mut table);
            uleb(action, &mut table);
        }

        let mut out = std::vec![DW_EH_PE_OMIT];
        if ttype {
            out.push(DW_EH_PE_ABSPTR);
            uleb(0x10, &mut out);
        } else {
            out.push(DW_EH_PE_OMIT);
        }
        out.push(DW_EH_PE_ULEB128);
        uleb(table.len() as u64, &mut out);
        out.extend(table);
        out.extend_from_slice(actions);
        out
    }

    #[test]
    fn test_actions() {
        // Call sites:
        // [0x10, 0x18): no landing pad
        // [0x20, 0x28): cleanup at 0x80
        // [0x30, 0x38): catch at 0x90 (action 1: ttype 1, next 0)
        // [0x40, 0x48): filter at 0xa0 (action 3: ttype -1, next 0)
        // [0x50, 0x58): catch at 0xb0 (action 5: ttype 0, next -2: cleanup + others)
        let actions = [1, 0, 0x7f, 0, 0, 0x7e];
        let data = lsda(
            &[
                (0x10, 8, 0, 0),
                (0x20, 8, 0x80, 0),
                (0x30, 8, 0x90, 1),
                (0x40, 8, 0xa0, 3),
                (0x50, 8, 0xb0, 5),
            ],
            &actions,
            true,
        );

        let func = 0x1000;
        let find = |ip: usize| unsafe { find_eh_action(data.as_ptr(), func, ip).unwrap() };

        assert_eq!(find(func + 0x12), EHAction::None);
        assert_eq!(find(func + 0x22), EHAction::Cleanup(func + 0x80));
        assert_eq!(find(func + 0x37), EHAction::Catch(func + 0x90));
        assert_eq!(find(func + 0x40), EHAction::Filter(func + 0xa0));
        assert_eq!(find(func + 0x54), EHAction::Catch(func + 0xb0));

        // Between and after the call sites.
        assert_eq!(find(func + 0x1c), EHAction::Terminate);
        assert_eq!(find(func + 0x100), EHAction::Terminate);
        // Before the first call site.
        assert_eq!(find(func + 0x2), EHAction::Terminate);
    }

    #[test]
    fn test_no_ttype() {
        let data = lsda(&[(0, 0x100, 0x200, 0)], &[], false);
        let r = unsafe { find_eh_action(data.as_ptr(), 0x4000, 0x4050) };
        assert_eq!(r, Ok(EHAction::Cleanup(0x4200)));
    }

    #[test]
    fn test_udata4_call_sites() {
        let mut data = std::vec![DW_EH_PE_OMIT, DW_EH_PE_OMIT, DW_EH_PE_UDATA4];
        let mut table = Vec::new();
        for v in [0x10u32, 0x10, 0x40] {
            table.extend_from_slice(&v.to_le_bytes());
        }
        table.push(0); // action
        uleb(table.len() as u64, &mut data);
        data.extend(table);

        let r = unsafe { find_eh_action(data.as_ptr(), 0x100, 0x118) };
        assert_eq!(r, Ok(EHAction::Cleanup(0x140)));
    }

    #[test]
    fn test_sleb128() {
        let bytes = [0x7f, 0x80, 0x7f, 0x02];
        let mut r = Reader {
            ptr: bytes.as_ptr(),
        };
        unsafe {
            assert_eq!(r.read_sleb128(), -1);
            assert_eq!(r.read_sleb128(), -128);
            assert_eq!(r.read_sleb128(), 2);
        }
    }

    #[test]
    fn test_unsupported_encoding() {
        // DW_EH_PE_datarel (0x30) for the call sites.
        let data = [DW_EH_PE_OMIT, DW_EH_PE_OMIT, 0x33, 4, 0, 0, 0, 0];
        let r = unsafe { find_eh_action(data.as_ptr(), 0, 0) };
        assert_eq!(r, Err(LsdaError::Encoding(0x33)));
    }
}
