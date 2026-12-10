//! How busy the GPU is now, for the title bar's system monitor
//! (`features::sysmon`). macOS reports it without special rights; other
//! systems report nothing here and the monitor leaves the GPU out.

/// Each graphics accelerator's utilization in percent, as the system
/// reports it; empty where it can't be read. Cheap enough to call every
/// couple of seconds, off the UI thread.
pub fn utilization() -> Vec<i64> {
    imp::utilization()
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void};

    use core_foundation::base::{CFAllocatorRef, CFType, CFTypeRef, TCFType, kCFAllocatorDefault};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};

    /// `io_object_t`, `io_iterator_t` and `io_registry_entry_t` are all
    /// Mach ports.
    type IoObject = u32;
    /// `kIOMainPortDefault` (`MACH_PORT_NULL`): the default main port.
    const MAIN_PORT_DEFAULT: u32 = 0;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingServices(
            main_port: u32,
            matching: *mut c_void,
            existing: *mut IoObject,
        ) -> i32;
        fn IOIteratorNext(iterator: IoObject) -> IoObject;
        fn IORegistryEntryCreateCFProperty(
            entry: IoObject,
            key: CFStringRef,
            allocator: CFAllocatorRef,
            options: u32,
        ) -> CFTypeRef;
        fn IOObjectRelease(object: IoObject) -> i32;
    }

    /// Every `IOAccelerator`'s `PerformanceStatistics` › `Device
    /// Utilization %` (what `ioreg -r -c IOAccelerator` prints).
    pub fn utilization() -> Vec<i64> {
        let mut values = Vec::new();
        // SAFETY: a NUL-terminated class name; the dictionary it returns
        // (or null) is consumed by IOServiceGetMatchingServices below.
        let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
        if matching.is_null() {
            return values;
        }
        let mut iterator: IoObject = 0;
        // SAFETY: `matching` is a valid matching dictionary, released by
        // this call whatever it returns; `iterator` is writable.
        if unsafe { IOServiceGetMatchingServices(MAIN_PORT_DEFAULT, matching, &mut iterator) } != 0
        {
            return values;
        }
        let stats_key = CFString::from_static_string("PerformanceStatistics");
        let utilization_key = CFString::from_static_string("Device Utilization %");
        loop {
            // SAFETY: `iterator` is the live iterator from above.
            let entry = unsafe { IOIteratorNext(iterator) };
            if entry == 0 {
                break;
            }
            // SAFETY: `entry` is a live registry entry and the key a valid
            // CFString; the property returned (or null) is ours to release.
            let property = unsafe {
                IORegistryEntryCreateCFProperty(
                    entry,
                    stats_key.as_concrete_TypeRef(),
                    kCFAllocatorDefault,
                    0,
                )
            };
            // SAFETY: `entry` came from IOIteratorNext and is released once.
            unsafe { IOObjectRelease(entry) };
            if property.is_null() {
                continue;
            }
            // SAFETY: a non-null CF object we own (the Create rule); the
            // wrapper releases it when dropped.
            let property = unsafe { CFType::wrap_under_create_rule(property) };
            if let Some(value) = device_utilization(&property, &utilization_key) {
                values.push(value);
            }
        }
        // SAFETY: the iterator is released once, after its last use.
        unsafe { IOObjectRelease(iterator) };
        values
    }

    /// `key`'s number in `stats` when `stats` is a dictionary holding one.
    fn device_utilization(stats: &CFType, key: &CFString) -> Option<i64> {
        if !stats.instance_of::<CFDictionary>() {
            return None;
        }
        // SAFETY: checked above to be a CFDictionary; the get rule retains
        // it for this wrapper's lifetime.
        let stats: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule(stats.as_CFTypeRef() as CFDictionaryRef) };
        stats.find(key)?.downcast::<CFNumber>()?.to_i64()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn utilization() -> Vec<i64> {
        Vec::new()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// Reads of the GPU in the leak check; a registry object left
    /// unreleased adds a send right per read, so at least this many.
    const READS: u64 = 2_000;
    /// Send rights other tests' threads in this process may open meanwhile
    /// (timers, windows): well above that noise, far below [`READS`].
    const NOISE: u64 = 100;
    /// `MACH_PORT_RIGHT_SEND`.
    const RIGHT_SEND: u32 = 0;

    unsafe extern "C" {
        static mach_task_self_: u32;
        fn mach_port_names(
            task: u32,
            names: *mut *mut u32,
            names_count: *mut u32,
            types: *mut *mut u32,
            types_count: *mut u32,
        ) -> i32;
        fn mach_port_get_refs(task: u32, name: u32, right: u32, refs: *mut u32) -> i32;
        fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
    }

    /// Send-right references this task holds; each leaked IOKit object
    /// holds one.
    fn send_refs() -> u64 {
        // SAFETY: reading the task's own port, set before `main`.
        let task = unsafe { mach_task_self_ };
        let (mut names, mut names_count) = (std::ptr::null_mut(), 0);
        let (mut types, mut types_count) = (std::ptr::null_mut(), 0);
        // SAFETY: every out-pointer is valid and writable.
        let status = unsafe {
            mach_port_names(
                task,
                &mut names,
                &mut names_count,
                &mut types,
                &mut types_count,
            )
        };
        assert_eq!(status, 0, "mach_port_names failed");
        // SAFETY: the kernel returned `names_count` names at `names`.
        let listed = unsafe { std::slice::from_raw_parts(names, names_count as usize) };
        let refs = listed
            .iter()
            .map(|&name| {
                let mut refs = 0;
                // SAFETY: `refs` is writable; a name gone meanwhile only
                // fails the call.
                let status = unsafe { mach_port_get_refs(task, name, RIGHT_SEND, &mut refs) };
                if status == 0 { u64::from(refs) } else { 0 }
            })
            .sum();
        // Both arrays are the kernel's allocations, ours to give back.
        for (array, count) in [(names, names_count), (types, types_count)] {
            // SAFETY: an array mach_port_names allocated, freed once.
            unsafe { vm_deallocate(task, array as usize, count as usize * size_of::<u32>()) };
        }
        refs
    }

    #[test]
    fn reading_the_gpu_releases_every_registry_object() {
        for value in super::utilization() {
            assert!((0..=100).contains(&value), "{value}");
        }
        let before = send_refs();
        for _ in 0..READS {
            std::hint::black_box(super::utilization());
        }
        let after = send_refs();
        assert!(
            after <= before + NOISE,
            "IOKit objects leaked: {before} send rights before, {after} after"
        );
    }
}
