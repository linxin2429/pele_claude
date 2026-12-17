use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail, ensure};
use sha2::{Digest, Sha256};
use url::Url;

use crate::files::{FileId, open_regular, private_id, rename_exclusive};

mod management;
pub use management::manage;

const KEEP_FILES: usize = 128;
const MIN_AGE: Duration = Duration::from_secs(60);
const MAX_BYTES: u64 = 2 * 1024 * 1024;

fn output_path() -> PathBuf {
    #[cfg(unix)]
    // SAFETY: geteuid 没有前置条件。
    let name = format!("pele-{}", unsafe { libc::geteuid() });
    #[cfg(windows)]
    let name = "pele";
    std::env::temp_dir().join(name)
}

fn output_dir(create: bool) -> Result<Option<PathBuf>> {
    let dir = output_path();
    ensure!(dir.is_absolute(), "临时目录必须是绝对路径");
    if create {
        #[cfg(unix)]
        use std::os::unix::fs::DirBuilderExt;
        #[cfg(unix)]
        let result = DirBuilder::new().mode(0o700).create(&dir);
        #[cfg(windows)]
        let result = DirBuilder::new().create(&dir);
        if let Err(err) = result
            && err.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(err).with_context(|| format!("无法创建 {}", dir.display()));
        }
    }
    let meta = match fs::symlink_metadata(&dir) {
        Ok(meta) => meta,
        Err(err) if !create && err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    #[cfg(unix)]
    let private = {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid 没有前置条件。
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
    };
    #[cfg(windows)]
    let private = {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    };
    ensure!(
        meta.is_dir() && private,
        "{} 不是当前用户独占的目录",
        dir.display()
    );
    Ok(Some(dir))
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn name(hash: &str, ext: &str) -> String {
    format!("{hash:.32}.{ext}")
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
struct Stamp {
    id: FileId,
    modified: SystemTime,
    size: u64,
}

fn stamp(file: &File) -> io::Result<Stamp> {
    let meta = file.metadata()?;
    Ok(Stamp {
        id: private_id(file)?,
        modified: meta.modified()?,
        size: meta.len(),
    })
}

fn contents(mut file: &File) -> Result<Vec<u8>> {
    ensure!(file.metadata()?.len() <= MAX_BYTES, "缓存文件内容过大");
    file.rewind()?;
    let mut data = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX_BYTES, "缓存文件内容过大");
    Ok(data)
}

struct Published {
    path: PathBuf,
    hash: String,
    // 从文件可见之前到标准输出交付结束始终持有共享锁，允许其他进程复用。
    file: File,
    created: Option<Stamp>,
}

impl Published {
    fn link(&self) -> Result<Link<'_>> {
        Ok(Link {
            url: Url::from_file_path(&self.path).map_err(|_| anyhow!("临时目录必须是绝对路径"))?,
            hash: &self.hash,
        })
    }

    fn rollback(self) -> Result<()> {
        if let Some(created) = self.created {
            drop(self.file);
            remove_if_unchanged(&self.path, &created)?;
        }
        Ok(())
    }
}

/// 复用时推进修改时间，作为其他进程已接手的标记。兼容低精度时间戳。
fn touch(file: &File) -> Result<()> {
    let old = file.metadata()?.modified()?;
    file.set_modified(SystemTime::now().max(old + Duration::from_nanos(100)))?;
    if file.metadata()?.modified()? <= old {
        file.set_modified(old + Duration::from_secs(2))?;
        ensure!(file.metadata()?.modified()? > old, "无法更新缓存时间");
    }
    Ok(())
}

fn publish(dir: &Path, data: &[u8], ext: &str) -> Result<Published> {
    let hash = digest(data);
    let path = dir.join(name(&hash, ext));
    // 处理打开前恰好被回收、提交前恰好被发布两种竞争。
    for _ in 0..3 {
        match open_regular(&path, true) {
            Ok(file) => {
                match file.try_lock_shared() {
                    Ok(()) => {}
                    Err(TryLockError::WouldBlock) => continue,
                    Err(err) => return Err(err.into()),
                }
                let current = match open_regular(&path, false) {
                    Ok(current) => current,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(err.into()),
                };
                if private_id(&current)? != private_id(&file)? {
                    continue;
                }
                ensure!(
                    contents(&file)? == data,
                    "{} 的内容与渲染结果不符，已保留原文件",
                    path.display()
                );
                touch(&file)?;
                return Ok(Published {
                    path,
                    hash,
                    file,
                    created: None,
                });
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).with_context(|| format!("无法复用 {}", path.display())),
        }
        let mut temp = tempfile::Builder::new().prefix(".tmp-").tempfile_in(dir)?;
        temp.write_all(data)?;
        temp.as_file().lock_shared()?;
        // 必须在发布前读取时间，发布后其他进程随时可能接手。
        let created = stamp(temp.as_file())?;
        match temp.persist_noclobber(&path) {
            Ok(file) => {
                return Ok(Published {
                    path,
                    hash,
                    file,
                    created: Some(created),
                });
            }
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.error.into()),
        }
    }
    bail!("{} 正被占用或在发布期间反复变化，请重试", path.display())
}

fn extension(path: &Path) -> Option<&str> {
    let (hash, ext) = path.file_name()?.to_str()?.split_once('.')?;
    (hash.len() == 32
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && matches!(ext, "svg" | "png"))
    .then_some(ext)
}

/// 用户导出的文件不能落在自动清理所管理的路径中。
pub fn check_export(path: &Path) -> Result<()> {
    if extension(path).is_some() && output_path().try_exists()? {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        ensure!(
            parent.canonicalize()? != output_path().canonicalize()?,
            "请将图片保存到 Pele 临时缓存之外"
        );
    }
    Ok(())
}

fn matches_contents(path: &Path, file: &File) -> Result<bool> {
    let Some(ext) = extension(path) else {
        return Ok(false);
    };
    let data = contents(file)?;
    let signature: &[u8] = match ext {
        "svg" => br#"<svg xmlns="http://www.w3.org/2000/svg" class="pele pele-"#,
        _ => b"\x89PNG\r\n\x1a\n",
    };
    Ok(data.starts_with(signature) && path.ends_with(name(&digest(&data), ext)))
}

/// 先移到独占目录，再核对实际移入的对象。即使在改名前一刻被替换，也不删除替身。
fn remove_checked(path: &Path, expected: &Stamp, file: File) -> Result<bool> {
    let dir = tempfile::Builder::new()
        .prefix(".remove-")
        .tempdir_in(path.parent().unwrap())?
        .keep();
    let moved = dir.join(path.file_name().unwrap());
    let result = (|| -> Result<bool> {
        rename_exclusive(path, &moved)?;
        let removed = (|| -> Result<bool> {
            let current = open_regular(&moved, false)?;
            if private_id(&current)? != expected.id
                || stamp(&file)? != *expected
                || !matches_contents(path, &file)?
            {
                return Ok(false);
            }
            fs::remove_file(&moved)?;
            Ok(true)
        })();
        if !matches!(removed, Ok(true)) {
            rename_exclusive(&moved, path)
                .with_context(|| format!("目标又有变化，请核对 {}", moved.display()))?;
        }
        removed
    })();
    drop(file);
    // 不递归删除。万一恢复失败，仍给用户留下原对象和具体位置。
    if let Err(err) = fs::remove_dir(&dir)
        && result.is_ok()
    {
        return Err(err.into());
    }
    result
}

fn remove_if_unchanged(path: &Path, expected: &Stamp) -> Result<bool> {
    let file = match open_regular(path, false) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(false),
        Err(err) => return Err(err.into()),
    }
    if stamp(&file)? != *expected || !matches_contents(path, &file)? {
        return Ok(false);
    }
    remove_checked(path, expected, file)
}

fn old_enough(now: SystemTime, modified: SystemTime, age: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|elapsed| elapsed >= age)
}

fn needs_pruning(dir: &Path, now: SystemTime) -> Result<bool> {
    // 常见情况只看目录项，文件数量未超限或都在保护期内时不用读取图片。
    let mut count = 0;
    let mut expired = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if extension(&entry.path()).is_some() && entry.file_type()?.is_file() {
            count += 1;
            if !expired {
                let meta = match entry.metadata() {
                    Ok(meta) => meta,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(err.into()),
                };
                expired = old_enough(now, meta.modified()?, MIN_AGE);
            }
            if count > KEEP_FILES && expired {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn prune(dir: &Path) -> Result<()> {
    let now = SystemTime::now();
    if !needs_pruning(dir, now)? {
        return Ok(());
    }
    // 只保存最新的 128 个有效文件。修改时间相同时按路径排序，避免并发清理选择不同的保留集。
    let old = |modified| old_enough(now, modified, MIN_AGE);
    let mut kept: BTreeMap<(SystemTime, PathBuf), Stamp> = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if extension(&path).is_none() || !entry.file_type()?.is_file() {
            continue;
        }
        let Ok(file) = open_regular(&path, false) else {
            continue;
        };
        let Ok(info) = stamp(&file) else { continue };
        if info.size > MAX_BYTES {
            continue;
        }
        let key = (info.modified, path);
        if kept.len() == KEEP_FILES {
            let (oldest, _) = kept.first_key_value().unwrap();
            if !old(oldest.0) && !old(info.modified) {
                continue;
            }
            if key < *oldest {
                // 删除前由 remove_if_unchanged 持独占锁核对内容。
                drop(file);
                remove_if_unchanged(&key.1, &info)?;
                continue;
            }
        }
        match file.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => continue,
            Err(err) => return Err(err.into()),
        }
        if !matches_contents(&key.1, &file)? {
            continue;
        }
        if kept.len() == KEEP_FILES {
            let ((_, path), info) = kept.pop_first().unwrap();
            remove_if_unchanged(&path, &info)?;
        }
        kept.insert(key, info);
    }
    Ok(())
}

pub struct Link<'a> {
    pub url: Url,
    pub hash: &'a str,
}

/// 只读取指定格式交付时的那份缓存。校验与保存共用这次读取的字节。
pub fn read_image(url: &str, hash: &str, ext: &str) -> Result<Vec<u8>> {
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "缺少有效的图片内容校验值"
    );
    let path = output_dir(false)?
        .context("原图链接已失效，缓存目录不存在")?
        .join(name(hash, ext));
    let expected = Url::from_file_path(&path).map_err(|_| anyhow!("临时目录必须是绝对路径"))?;
    ensure!(url == expected.as_str(), "原图链接与缓存路径或格式不符");
    let file = open_regular(&path, false).context("原图链接已失效或不可读，请刷新后重新选图")?;
    file.try_lock_shared().context("原图正在清理，请重试")?;
    private_id(&file)?;
    let data = contents(&file)?;
    ensure!(digest(&data) == hash, "原图内容已变化，未保存");
    Ok(data)
}

pub fn deliver(
    svg: &[u8],
    png: &[u8],
    send: impl FnOnce(Link<'_>, Link<'_>) -> Result<()>,
) -> Result<()> {
    let dir = output_dir(true)?.context("未创建缓存目录")?;
    let mut files = Vec::with_capacity(2);
    let result = (|| {
        files.push(publish(&dir, svg, "svg")?);
        files.push(publish(&dir, png, "png")?);
        send(files[0].link()?, files[1].link()?)
    })();
    if let Err(mut err) = result {
        for file in files {
            if let Err(cleanup) = file.rollback() {
                err = err.context(format!("回滚临时文件失败：{cleanup:#}"));
            }
        }
        return Err(err);
    }
    if let Err(err) = prune(&dir) {
        eprintln!("Pele 清理旧文件失败：{err:#}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

    #[test]
    fn rollback_recognizes_a_new_file_published_under_a_recently_deleted_name() {
        let dir = tempfile::tempdir().unwrap();
        let old = publish(dir.path(), PNG, "png").unwrap();
        drop(old.file);
        fs::remove_file(&old.path).unwrap();
        let fresh = publish(dir.path(), PNG, "png").unwrap();
        // NTFS 的文件名隧道缓存可能让新对象继承刚删除的同名文件的创建时间。
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTimesExt;
            let previous = SystemTime::now() - Duration::from_secs(3600);
            fresh
                .file
                .set_times(fs::FileTimes::new().set_created(previous))
                .unwrap();
        }
        assert_eq!(
            stamp(&fresh.file).unwrap(),
            *fresh.created.as_ref().unwrap()
        );
        fresh.rollback().unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn pruning_keeps_all_recent_files_and_protects_a_slow_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        let slow = publish(dir.path(), PNG, "png").unwrap();
        slow.file.set_modified(old).unwrap();
        let stale = publish(dir.path(), &[PNG, b"other"].concat(), "png").unwrap();
        stale.file.set_modified(old).unwrap();
        drop(stale.file);
        for i in 0..KEEP_FILES + 8 {
            publish(dir.path(), &[PNG, &i.to_le_bytes()].concat(), "png").unwrap();
        }
        prune(dir.path()).unwrap();
        assert!(!stale.path.exists());
        assert_eq!(fs::read(&slow.path).unwrap(), PNG);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), KEEP_FILES + 9);
        drop(slow.file);
        prune(dir.path()).unwrap();
        assert!(!slow.path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), KEEP_FILES + 8);
    }

    #[test]
    fn cleanup_rechecks_the_object_moved_after_validation() {
        let dir = tempfile::tempdir().unwrap();
        let first = publish(dir.path(), PNG, "png").unwrap();
        let path = first.path;
        let expected = first.created.unwrap();
        drop(first.file);
        let locked = open_regular(&path, false).unwrap();
        locked.lock().unwrap();
        // 已持有原文件的锁，但改名前路径被换成字节和时间都相同的另一个文件。
        let old = dir.path().join("old");
        fs::rename(&path, &old).unwrap();
        let second = publish(dir.path(), PNG, "png").unwrap();
        second.file.set_modified(expected.modified).unwrap();
        let id = private_id(&second.file).unwrap();
        drop(second);
        assert!(!remove_checked(&path, &expected, locked).unwrap());
        assert_eq!(private_id(&File::open(&path).unwrap()).unwrap(), id);
        assert_eq!(fs::read(&path).unwrap(), PNG);
        assert_eq!(fs::read(old).unwrap(), PNG);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn cleanup_skips_active_reused_and_tampered_files() {
        let dir = tempfile::tempdir().unwrap();
        let first = publish(dir.path(), PNG, "png").unwrap();
        let path = &first.path;
        let original = first.created.as_ref().unwrap();
        assert!(!remove_if_unchanged(path, original).unwrap());
        let reused = publish(dir.path(), PNG, "png").unwrap();
        let touched = stamp(&reused.file).unwrap();
        drop(reused);
        drop(first.file);
        assert!(!remove_if_unchanged(path, original).unwrap());
        let data = b"\x89PNG\r\n\x1a\nchanged";
        fs::write(path, data).unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(touched.modified)
            .unwrap();
        assert!(!remove_if_unchanged(path, &touched).unwrap());
        assert_eq!(fs::read(path).unwrap(), data);
    }
}
