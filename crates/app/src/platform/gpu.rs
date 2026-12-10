//! How busy the GPU is now, for the title bar's system monitor
//! (`features::sysmon`). macOS reports it from IOKit, Windows from the
//! performance counters Task Manager uses, Linux from sysfs (AMD, Intel)
//! and `nvidia-smi` (NVIDIA); none needs special rights. Where it can't be
//! read the reader reports nothing and the monitor leaves the GPU out.

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// The GPUs' reader, kept between samples (Windows keeps its counter query
/// open, Intel on Linux compares idle time with the previous sample). Lives
/// on the sampler's background task.
pub struct Gpu {
    #[cfg(target_os = "macos")]
    reader: macos::Reader,
    #[cfg(windows)]
    reader: windows::Reader,
    #[cfg(target_os = "linux")]
    reader: linux::Reader,
}

impl Gpu {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            reader: macos::Reader,
            #[cfg(windows)]
            reader: windows::Reader::open(),
            #[cfg(target_os = "linux")]
            reader: linux::Reader::system(),
        }
    }

    /// Each graphics accelerator's utilization in percent, as the system
    /// reports it; empty where it can't be read. Cheap enough to call every
    /// couple of seconds, off the UI thread.
    pub fn read(&mut self) -> Vec<i64> {
        #[cfg(target_os = "macos")]
        return self.reader.read();
        #[cfg(windows)]
        return self.reader.read();
        #[cfg(target_os = "linux")]
        return self.reader.read(std::time::Instant::now());
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        Vec::new()
    }
}
