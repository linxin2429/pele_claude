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

#[cfg(unix)]
pub type FileId = (u64, u64);
#[cfg(windows)]
pub type FileId = [u8; 16];

/// 核对已打开的对象。硬链接可能位于缓存之外，不能更新其时间或删除。
#[cfg(unix)]
pub fn private_id(file: &File) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    // SAFETY: geteuid 没有前置条件。
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(io::Error::other("不是当前用户独占的缓存文件"));
    }
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
pub fn private_id(file: &File) -> io::Result<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_INFO, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx,
    };
    let mut meta = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 文件在调用期间保持打开，输出结构可写。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut meta) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if meta.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || meta.nNumberOfLinks != 1 {
        return Err(io::Error::other("不是独立的缓存文件"));
    }
    // 所有比较和改名都在同一缓存目录所在的卷内。NTFS 复用刚删除的名称时可能
    // 继承旧创建时间，所以按卷内文件标识核对对象。清理预览另外校验创建时间。
    let mut id = FILE_ID_INFO::default();
    // SAFETY: id 是 FileIdInfo 对应的输出结构，在整个调用期间有效。
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(id.FileId.Identifier)
}

#[cfg(unix)]
#[path = "rename.rs"]
mod rename;

/// 恢复被替换的对象时也不能覆盖新占用的路径。
#[cfg(unix)]
pub fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    rename::rename(from, to, false)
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
