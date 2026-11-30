//! There is no MMU on Armv8-M, so virtual addresses are physical addresses.

use super::ArmV8M;
use crate::{
    addr::{phy_addr::PhyAddr, virt_addr::VirtAddr, Addr},
    paging::{Flags, MapError, Mapper},
};

impl Mapper for ArmV8M {
    fn vm_to_phy(vm_addr: VirtAddr) -> Option<PhyAddr> {
        Some(PhyAddr::new(vm_addr.as_usize()))
    }

    unsafe fn map(vm_addr: VirtAddr, phy_addr: PhyAddr, _flags: Flags) -> Result<(), MapError> {
        // Only the identity mapping exists.
        if vm_addr.as_usize() == phy_addr.as_usize() {
            Ok(())
        } else {
            Err(MapError::InvalidPageTable)
        }
    }

    unsafe fn unmap(_vm_addr: VirtAddr) {}
}
