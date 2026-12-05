pub mod fbcon;
// The console font: one copy, in the SDK (desogui draws program text with the same font).
#[path = "../../sdk/desogui/src/font.rs"]
pub mod font;
pub mod keyboard;
pub mod mouse;
pub mod nvme;
pub mod pci;
pub mod ps2;
pub mod rtc;
pub mod serial;
pub mod virtio_blk;
