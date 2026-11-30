//! Virtual register set.

/// The index of the stack pointer.
pub const SP: usize = 13;
/// The index of the link register.
pub const LR: usize = 14;
/// The index of the program counter.
pub const PC: usize = 15;

/// The virtual register set (VRS) of a frame being unwound.
///
/// The layout is used by the assembly functions of the unwinder:
/// r0-r15 at offset 0, and d0-d15 at offset 64.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Vrs {
    /// r0-r15
    pub core: [u32; 16],
    /// d0-d15 (s0-s31)
    pub vfp: [u64; 16],
}

/// The size of [`Vrs`], which the assembly functions reserve on the stack.
pub const VRS_SIZE: usize = 16 * 4 + 16 * 8;

const _: () = assert!(core::mem::size_of::<Vrs>() == VRS_SIZE);
