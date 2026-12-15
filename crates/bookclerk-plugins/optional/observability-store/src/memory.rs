//! Hands memory the store has freed back to the system.
//!
//! A query or a merge decodes many megabytes of rows and frees them when it
//! ends. glibc's allocator keeps freed heap memory for reuse, so without
//! this the guest's resident size stays at its largest query for the rest
//! of its life: measured on a 1 GiB demo container, one 15-minute query
//! took the store from 35 to 80 MiB and it stayed there. Other platforms'
//! allocators return such memory on their own, so this does nothing there.

/// Returns the heap's free memory to the system (glibc on Linux only).
pub fn release_freed() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` only walks glibc's own arenas under their locks
    // and releases pages none of them hands out; it takes no pointer and
    // has no precondition beyond a running glibc allocator, which every
    // glibc process has.
    #[allow(unsafe_code)]
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn releasing_after_a_large_free_keeps_the_heap_usable() {
        let big = vec![7_u8; 32 << 20];
        assert_eq!(big[1 << 20], 7);
        drop(big);
        super::release_freed();
        let again = vec![1_u8; 1 << 20];
        assert_eq!(again.iter().map(|&b| u64::from(b)).sum::<u64>(), 1 << 20);
    }
}
