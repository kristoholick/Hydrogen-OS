//! The program's heap: the kernel's size-class heap (`hydrogen_mm`), with pages from the
//! memory system calls instead of the kernel's frame allocator.

use crate::memory;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use hydrogen_mm::heap::{PageSource, SizeClassHeap};
use hydrogen_mm::runs::Runs;

const PAGE: usize = memory::PAGE as usize;
/// One bit per page of the memory region (32 KiB).
const WORDS: usize = ((memory::END - memory::START) / memory::PAGE / 64) as usize;

struct KernelPages {
    addresses: Runs<WORDS>,
}

// SAFETY: a run of addresses is handed out only after the kernel mapped fresh read-write pages
// there, and `Runs` never hands the same addresses out twice; `free_pages` gives them back to
// the kernel before the addresses can be reused.
unsafe impl PageSource for KernelPages {
    fn alloc_pages(&mut self, count: usize) -> Option<NonNull<u8>> {
        let first = self.addresses.take(count)?;
        let start = memory::START + (first * PAGE) as u64;
        if memory::map(start, count as u64).is_err() {
            assert!(self.addresses.give_back(first, count));
            return None;
        }
        NonNull::new(start as *mut u8)
    }

    unsafe fn free_pages(&mut self, ptr: NonNull<u8>, count: usize) {
        let start = ptr.as_ptr() as u64;
        memory::unmap(start, count as u64).expect("the kernel refused to take heap pages back");
        assert!(self.addresses.give_back(((start - memory::START) / memory::PAGE) as usize, count), "heap pages freed twice");
    }
}

struct Heap {
    heap: UnsafeCell<SizeClassHeap<KernelPages>>,
    busy: AtomicBool,
}

// SAFETY: a program has one thread and no signal handlers, so the heap is never used from two
// places at once; `busy` turns a mistake there into a clear panic instead of corruption.
unsafe impl Sync for Heap {}

impl Heap {
    fn with<R>(&self, f: impl FnOnce(&mut SizeClassHeap<KernelPages>) -> R) -> R {
        assert!(!self.busy.swap(true, Ordering::Acquire), "heap used re-entrantly");
        // SAFETY: `busy` makes this the only reference.
        let r = f(unsafe { &mut *self.heap.get() });
        self.busy.store(false, Ordering::Release);
        r
    }
}

// SAFETY: `SizeClassHeap` returns unique, aligned blocks (null on failure) and takes back only
// what it handed out.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|h| h.alloc(layout))
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded `GlobalAlloc` contract.
        self.with(|h| unsafe { h.dealloc(ptr, layout) })
    }
}

#[global_allocator]
static HEAP: Heap = Heap { heap: UnsafeCell::new(SizeClassHeap::new(KernelPages { addresses: Runs::new() })), busy: AtomicBool::new(false) };

