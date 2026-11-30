//! Device drivers. Each one stays small and owns its hardware exclusively.
pub mod acpi;
#[cfg(not(feature = "no-disks"))]
pub mod block;
pub mod console;
#[cfg(not(feature = "no-disks"))]
pub mod dma;
pub mod framebuffer;
pub mod keyboard;
pub mod mouse;
#[cfg(not(feature = "no-disks"))]
pub mod nvme;
pub mod pci;
pub mod serial;
pub mod xhci;
#[cfg(not(feature = "no-disks"))]
pub mod virtio_blk;
