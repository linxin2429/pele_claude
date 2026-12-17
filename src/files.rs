use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub fn path(value: &str) -> Result<PathBuf> {
    Ok(match value.strip_prefix("~/") {
        Some(relative) => std::env::home_dir()
            .context("找不到用户目录")?
            .join(relative),
        None => PathBuf::from(value),
    })
}

/// 用户指定的输入可以是指向普通文件的链接。打开管道时避免等待写入端。
pub fn input(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    regular(&options, path)
}

/// 缓存中不跟随符号链接，也不能因同名管道而阻塞。
pub fn open_regular(path: &Path, write: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    regular(&options, path)
}

fn regular(options: &OpenOptions, path: &Path) -> io::Result<File> {
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("需要普通文件"));
    }
    Ok(file)
}

/// 核对已打开的对象。硬链接可能位于缓存之外，不能更新其时间或删除。
#[cfg(unix)]
pub fn private_id(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    // SAFETY: geteuid 没有前置条件。
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(io::Error::other("不是当前用户独占的缓存文件"));
    }
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
pub fn private_id(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
    };
    let mut meta = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 文件在调用期间保持打开，输出结构可写。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut meta) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if meta.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || meta.nNumberOfLinks != 1 {
        return Err(io::Error::other("不是独立的缓存文件"));
    }
    // 所有移动都在同一目录所在的卷内，文件索引和创建时间一起比对。
    Ok((
        file.metadata()?.creation_time(),
        u64::from(meta.nFileIndexHigh) << 32 | u64::from(meta.nFileIndexLow),
    ))
}

/// 恢复被替换的对象时也不能覆盖新占用的路径。
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: 两个路径都是在调用期间有效的、以 NUL 结尾的字符串。
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "系统不支持安全移动",
    ))
}

#[cfg(windows)]
pub fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // SAFETY: 两个路径均为有效的 UTF-16 文件名，标志 0 禁止覆盖。
    if unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
