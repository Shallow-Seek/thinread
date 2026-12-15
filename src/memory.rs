//! Give freed heap memory back to the system.
//!
//! glibc keeps freed memory in per-thread arenas instead of returning it.
//! Decoding scanned pages allocates and frees large buffers on many threads,
//! so the reader stayed near its peak after those documents closed.
//! [`configure`] caps the number of arenas and [`trim`] returns their free
//! pages; the page workers trim once they have been idle for a moment.
//!
//! Page textures need nothing here: GPUI drops an image from its atlas on
//! the frame after the last reference to it goes (`Window::draw`).

#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe extern "C" {
    fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    fn malloc_trim(pad: usize) -> std::ffi::c_int;
}

/// Cap malloc arenas. Call before starting threads.
pub fn configure() {
    // glibc's M_ARENA_MAX. The default allows eight arenas per core, and the
    // reader runs a few dozen threads, each able to keep its own free memory.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        mallopt(-8, 4);
    }
}

/// Return free heap pages to the system.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        malloc_trim(0);
    }
}
