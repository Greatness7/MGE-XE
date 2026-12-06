//! Machine memory queries for sizing work to the host.

/// Returns the machine's installed physical memory in bytes, or `None` when the query fails.
///
/// This is the total the OS can use, not what is free now. Free memory moves with whatever else is
/// running, so a choice based on it could flip between two runs on the same machine.
pub fn installed_physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a writable `MEMORYSTATUSEX` with `dwLength` set, as the API requires.
    let filled = unsafe { GlobalMemoryStatusEx(&mut status) };
    (filled != 0).then_some(status.ullTotalPhys)
}
