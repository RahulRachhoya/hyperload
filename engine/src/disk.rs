//! File-system helpers for the download file.

use std::fs::File;
use std::io;
use std::path::Path;

/// Mark a file sparse so setting its length neither reserves the space nor makes NTFS zero-fill
/// everything before a write far into the file (which stalled multi-GB downloads for minutes).
#[cfg(windows)]
pub fn set_sparse(f: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    let mut returned = 0u32;
    // SAFETY: valid open handle; FSCTL_SET_SPARSE takes no buffers.
    let ok = unsafe {
        DeviceIoControl(f.as_raw_handle() as _, FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut())
    };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Other platforms' common file systems leave unwritten ranges unallocated already.
#[cfg(not(windows))]
pub fn set_sparse(_: &File) -> io::Result<()> {
    Ok(())
}

/// Bytes the current user may still write on the volume holding `dir`.
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: NUL-terminated path; the other out-pointers may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
pub fn free_space(_: &Path) -> Option<u64> {
    None // ponytail: no check off Windows; add statvfs if the engine ships there.
}

pub fn gib(n: u64) -> String {
    format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};
    use std::time::Instant;

    #[test]
    fn writing_far_into_a_large_sparse_file_is_instant() {
        let path = std::env::temp_dir().join(format!("hyperload-sparse-{}.tmp", std::process::id()));
        let mut f = File::create(&path).unwrap();
        set_sparse(&f).unwrap();
        f.set_len(64 << 30).unwrap(); // 64 GiB, far beyond what a test may allocate
        let t = Instant::now();
        f.seek(SeekFrom::Start(48 << 30)).unwrap();
        f.write_all(b"hello").unwrap();
        f.sync_all().unwrap();
        let took = t.elapsed();
        drop(f);
        std::fs::remove_file(&path).unwrap();
        assert!(took.as_secs() < 2, "write took {took:?}");
        assert!(free_space(&std::env::temp_dir()).is_some_and(|n| n > 0));
    }
}
