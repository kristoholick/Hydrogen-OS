//! Files and folders. For now one file system in memory (`hydrogen_fs::ramfs`): `/` with the boot
//! archive unpacked into `/boot` and an empty `/tmp`. Lost at reboot.

use crate::sync::IrqMutex;
use crate::{boot, kprintln};
use alloc::string::String;
use alloc::vec::Vec;
use hydrogen_fs::ramfs::{Kind, RamFs};

/// The Limine module with the boot files (made by the Makefile from apps and boot/files/).
pub const ARCHIVE: &str = "bootfiles.tar";
/// Most file contents the file system may hold in memory (archive files cost nothing until
/// changed), and most files and folders.
const MAX_BYTES: usize = 64 << 20;
const MAX_NODES: usize = 65_536;

static FS: IrqMutex<Option<RamFs>> = IrqMutex::new(None);

pub fn init() {
    let mut fs = RamFs::new(MAX_BYTES, MAX_NODES);
    fs.create_dir("/boot").expect("new file system");
    fs.create_dir("/tmp").expect("new file system");
    match boot::module(ARCHIVE) {
        None => kprintln!("[hydrogen] boot files: WARNING: {} is missing, /boot is empty", ARCHIVE),
        Some(archive) => match fs.unpack("/boot", archive) {
            Ok((files, folders)) => kprintln!(
                "[hydrogen] boot files: {} files, {} folders from {} ({} KiB), unpacked into /boot without copying",
                files, folders, ARCHIVE, archive.len() / 1024
            ),
            Err(e) => kprintln!("[hydrogen] boot files: {} REFUSED ({:?}), /boot is empty", ARCHIVE, e),
        },
    }
    *FS.lock() = Some(fs);
}

/// Work on the file system. Holds a lock with interrupts off: keep `f` short.
pub fn with<R>(f: impl FnOnce(&mut RamFs) -> R) -> R {
    f(FS.lock().as_mut().expect("file system not initialised"))
}

/// Contents of an unchanged file from the boot archive (no copy).
pub fn archive_file(path: &str) -> Option<&'static [u8]> {
    with(|fs| fs.lookup(path).ok().and_then(|id| fs.archive_data(id)))
}

/// Every folder and file under `path`, sorted by path (so folders come before their contents).
pub fn walk(path: &str) -> Vec<(String, Kind, u64)> {
    let mut out = Vec::new();
    let mut todo = alloc::vec![String::from(path)];
    while let Some(dir) = todo.pop() {
        let entries = with(|fs| {
            let id = fs.lookup(&dir).ok()?;
            let list = fs.list(id).ok()?;
            Some(list.into_iter().map(|(name, id)| (name, fs.info(id).expect("listed"))).collect::<Vec<_>>())
        });
        for (name, info) in entries.unwrap_or_default() {
            let full = if dir == "/" { alloc::format!("/{name}") } else { alloc::format!("{dir}/{name}") };
            if info.kind == Kind::Dir {
                todo.push(full.clone());
            }
            out.push((full, info.kind, info.size));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// FNV-1a, 64 bits: lets a test compare file contents without printing them.
pub fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// Log every boot file with its size and checksum, for `make test-ramfs`.
pub fn log_boot_files() {
    for (path, kind, size) in walk("/boot") {
        match kind {
            Kind::Dir => kprintln!("[hydrogen] boot folder {}", path),
            Kind::File => {
                let sum = archive_file(&path).map_or(0, fnv1a);
                kprintln!("[hydrogen] boot file {} {} bytes fnv1a {:016x}", path, size, sum);
            }
        }
    }
}
