use std::io;
use std::path::Path;

/// 只使用文件系统支持的原子操作。跨设备或不支持时保留原目录，拒绝非原子的复制替代。
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn rename(from: &Path, to: &Path, exchange: bool) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: 两个路径都是在调用期间有效的、以 NUL 结尾的字符串。
    #[cfg(target_os = "linux")]
    let result = unsafe {
        let flag = if exchange {
            libc::RENAME_EXCHANGE
        } else {
            libc::RENAME_NOREPLACE
        };
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flag,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe {
        let flag = if exchange {
            libc::RENAME_SWAP
        } else {
            libc::RENAME_EXCL
        };
        libc::renamex_np(from.as_ptr(), to.as_ptr(), flag)
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn rename(_: &Path, _: &Path, _: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "系统不支持安全移动",
    ))
}
