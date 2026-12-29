// SPDX-License-Identifier: MIT OR Apache-2.0
use mesh_node::NodeNum;

pub(crate) fn node_num() -> NodeNum {
    let n = ficr_deviceid0();
    if let Some(num) = NodeNum::new(n) {
        return num;
    }
    if let Some(num) = NodeNum::new(n.wrapping_add(1)) {
        return num;
    }
    NodeNum::ONE
}

pub(crate) fn mac_addr() -> [u8; 6] {
    let id = ficr_deviceid0().to_le_bytes();
    [
        0x02,
        0xC0,
        id.first().copied().unwrap_or(0),
        id.get(1).copied().unwrap_or(0),
        id.get(2).copied().unwrap_or(0),
        id.get(3).copied().unwrap_or(0),
    ]
}

fn ficr_deviceid0() -> u32 {
    // nRF52840 Product Spec: FICR.DEVICEID[0] @ 0x1000_0060
    let ptr = 0x1000_0060 as *const u32;
    #[expect(
        unsafe_code,
        reason = "FICR.DEVICEID[0] is a fixed read-only MMIO register on nRF52840"
    )]
    unsafe {
        core::ptr::read_volatile(ptr)
    }
}
