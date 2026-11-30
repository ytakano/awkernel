//! A stack unwinder for ARM EHABI in pure Rust.
//!
//! ARM EHABI (Exception Handling ABI for the Arm Architecture, IHI 0038)
//! describes how to unwind a frame by `.ARM.exidx` and `.ARM.extab`, instead
//! of `.eh_frame` of DWARF. Rust emits only EHABI tables for 32-bit Arm
//! targets such as `thumbv8m.main-none-eabihf`, and the standard library has
//! no unwinder for `target_os = "none"`.
//!
//! This crate provides
//!
//! - the unwinder: `_Unwind_RaiseException`, `_Unwind_Resume`,
//!   `_Unwind_Backtrace`, and the personality routines of the compact model
//!   (`__aeabi_unwind_cpp_pr0`, `pr1`, and `pr2`),
//! - the personality routine of Rust (`rust_eh_personality`), and
//! - `begin_panic()` and `catch_unwind()`.
//!
//! The API is the same as the `unwinding` crate, which supports only DWARF:
//! [`abi::_Unwind_Backtrace`], [`abi::_Unwind_GetIP`],
//! [`panic::begin_panic`], and [`panic::catch_unwind`].
//!
//! The decoders of the tables ([`opcodes`], [`exidx`], and [`lsda`]) are
//! independent of the target, and are tested on the host.
//!
//! # Requirements
//!
//! - Thumb-2 with an FPU of 16 double-precision registers (e.g. Armv8-M
//!   Mainline with the FP extension). The registers saved and restored are
//!   r0-r15 and d0-d15.
//! - The linker script defines `__exidx_start` and `__exidx_end` around
//!   `.ARM.exidx`.
//! - Assembly functions that must not be unwound through (e.g. exception
//!   entries and thread entries) are marked by `.fnstart`, `.cantunwind`,
//!   and `.fnend`.
//! - `-C panic=unwind`. With `-C panic=abort`, only the decoders and
//!   `_Unwind_Backtrace` are available (and the tables are not emitted).

#![no_std]
#![cfg_attr(
    all(target_arch = "arm", target_os = "none", panic = "unwind"),
    feature(lang_items, core_intrinsics)
)]
#![cfg_attr(
    all(target_arch = "arm", target_os = "none", panic = "unwind"),
    allow(internal_features)
)]

extern crate alloc;

pub mod exidx;
pub mod lsda;
pub mod memory;
pub mod opcodes;
pub mod vrs;

#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod abi;

#[cfg(all(target_arch = "arm", target_os = "none"))]
mod unwinder;

#[cfg(all(target_arch = "arm", target_os = "none", panic = "unwind"))]
mod personality;

#[cfg(all(target_arch = "arm", target_os = "none", panic = "unwind"))]
pub mod panic;
