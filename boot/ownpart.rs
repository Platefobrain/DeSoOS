// The partition a boot program was started from – the selector (dssel.rs) passes it to the slot's
// DSB, a DSB started directly (dsb.rs, a USB stick) finds its own.

use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams};
use uefi::proto::device_path::media::PartitionSignature;
use uefi::proto::device_path::{DevicePath, DevicePathNodeEnum};
use uefi::proto::loaded_image::LoadedImage;

/// The unique GUID of the partition this program was loaded from (GPT signature of the
/// HardDrive node of its device path); zeros when there is none.
pub fn own_partition() -> [u8; 16] {
    let image = boot::image_handle();
    let Ok(li) = boot::open_protocol_exclusive::<LoadedImage>(image) else { return [0; 16] };
    let Some(dev) = li.device() else { return [0; 16] };
    drop(li);
    // Opened only to read it, while nothing else runs.
    let params = OpenProtocolParams { handle: dev, agent: image, controller: None };
    let Ok(dp) = (unsafe { boot::open_protocol::<DevicePath>(params, OpenProtocolAttributes::GetProtocol) }) else { return [0; 16] };
    for node in dp.node_iter() {
        if let Ok(DevicePathNodeEnum::MediaHardDrive(hd)) = node.as_enum() {
            if let PartitionSignature::Guid(g) = hd.partition_signature() {
                return g.to_bytes();
            }
        }
    }
    [0; 16]
}
