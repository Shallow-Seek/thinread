//! Give freed heap memory back to the system.
//!
//! glibc keeps freed memory in per-thread arenas and returns it on its own
//! only from an arena's top end. Decoding scanned pages allocates and frees
//! large buffers on many threads, so the reader stayed near its peak after
//! those documents closed. [`trim`] returns every free page; the page
//! workers call it once they have been idle for a moment. Capping the
//! number of arenas saved only 10-20 MiB more, so the default is kept.
//!
//! Page textures need nothing here: GPUI drops an image from its atlas on
//! the frame after the last reference to it goes (`Window::draw`).

#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe extern "C" {
    fn malloc_trim(pad: usize) -> std::ffi::c_int;
}

/// Return free heap pages to the system.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        malloc_trim(0);
    }
}
