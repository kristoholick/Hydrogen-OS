//! Device drivers. Each one stays small and owns its hardware exclusively.
pub mod acpi;
pub mod console;
pub mod framebuffer;
pub mod keyboard;
pub mod mouse;
pub mod pci;
pub mod serial;
pub mod xhci;
