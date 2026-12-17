use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::json;

use crate::cache;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Request {
    Source { source: String },
    Image { url: String, sha256: String },
}

pub fn path(value: &str) -> Result<PathBuf> {
    Ok(match value.strip_prefix("~/") {
        Some(relative) => std::env::home_dir()
            .context("找不到用户目录")?
            .join(relative),
        None => PathBuf::from(value),
    })
}

pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 提交时才决定目标是否可用。临时文件始终位于目标目录，不跨文件系统。
fn stage(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::Builder::new()
        .prefix(".pele-save-")
        .tempfile_in(dir)
        .with_context(|| format!("无法在 {} 暂存，请检查目录和写权限", dir.display()))?;
    if let Err(err) = write(temp.as_file_mut()).and_then(|()| temp.as_file().sync_all()) {
        let mut failure = anyhow::Error::new(err).context("写入暂存文件失败");
        if let Err(err) = temp.close() {
            failure = failure.context(format!("清理暂存文件失败：{err}"));
        }
        return Err(failure);
    }
    if let Err(err) = temp.persist_noclobber(path) {
        let reason = if err.error.kind() == io::ErrorKind::AlreadyExists {
            "目标已存在，未覆盖"
        } else {
            "无法发布文件"
        };
        let mut failure =
            anyhow::Error::new(err.error).context(format!("{reason} {}", path.display()));
        if let Err(err) = err.file.close() {
            failure = failure.context(format!("清理暂存文件失败：{err}"));
        }
        return Err(failure);
    }
    Ok(())
}

pub fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    cache::check_export(path)?;
    stage(path, |file| file.write_all(data))
}

pub fn save(value: &str) -> Result<()> {
    let dest = path(value)?;
    let ext = extension(&dest);
    // 20,000 个 UTF-16 单元全部转为 JSON 转义后也不超过 128 KiB。
    let mut bytes = Vec::new();
    io::stdin().take(128 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 128 * 1024, "保存请求过大");
    let request: Request = serde_json::from_slice(&bytes).context("保存请求格式无效")?;
    let data = match (ext.as_str(), request) {
        ("mmd", Request::Source { source }) => {
            ensure!(
                source.encode_utf16().count() <= 20_000,
                "Mermaid 源码超过 20,000 字符"
            );
            source.into_bytes()
        }
        ("svg" | "png", Request::Image { url, sha256 }) => cache::read_image(&url, &sha256, &ext)?,
        _ => bail!("保存内容与扩展名不匹配，支持 .svg、.png、.mmd"),
    };
    write_new(&dest, &data)?;
    // 导出物属于用户。回执失败时保留已提交的文件，提醒调用方先核实结果。
    let response = json!({ "path": dest, "bytes": data.len() });
    let mut out = io::stdout().lock();
    out.write_all(response.to_string().as_bytes())
        .and_then(|()| out.flush())
        .with_context(|| format!("已保存到 {}，但无法发送回执", dest.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn partial_write_and_publish_race_preserve_destination_and_allow_retry() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("output.svg");
        let failed = stage(&target, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("disk full"))
        });
        assert!(format!("{:#}", failed.unwrap_err()).contains("disk full"));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let lost = stage(&target, |file| {
            file.write_all(b"complete")?;
            fs::write(&target, b"winner")
        });
        assert!(lost.unwrap_err().to_string().contains("未覆盖"));
        assert_eq!(fs::read(&target).unwrap(), b"winner");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        fs::remove_file(&target).unwrap();
        write_new(&target, b"retry").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"retry");
    }
}
