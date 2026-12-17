use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::{
    MAX_BYTES, MIN_AGE, Stamp, digest, extension, matches_contents, open_regular, output_dir,
    remove_checked, stamp,
};

// 只在命令进程和会话内存之间交接一批预览，不在临时目录写清单。
const BATCH: usize = 256;
const INPUT_LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    file: String,
    stamp: String,
}

#[derive(Default, Serialize)]
struct Failures {
    count: usize,
    examples: Vec<String>,
}

impl Failures {
    fn record(&mut self, name: &str, err: anyhow::Error) {
        self.count += 1;
        if self.examples.len() < 3 {
            self.examples.push(format!("{name} · {err:#}"));
        }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    files: usize,
    bytes: u64,
    eligible: usize,
    eligible_bytes: u64,
    items: Vec<Candidate>,
    planned_bytes: u64,
    failures: Failures,
}

#[derive(Default, Serialize)]
struct Report {
    removed: usize,
    bytes: u64,
    skipped: usize,
    failures: Failures,
}

// 文件标识和纳秒时间会超过 JS 整数精度，只传递摘要。Unix 额外防止 inode 被重用。
fn fingerprint(file: &File, info: &Stamp) -> Result<String> {
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        (meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(windows)]
    let changed = file.metadata()?.created()?;
    Ok(digest(&serde_json::to_vec(&(info, changed))?))
}

fn old_enough(now: SystemTime, modified: SystemTime, age: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|elapsed| elapsed >= age)
}

impl Preview {
    fn inspect(
        &mut self,
        path: &Path,
        name: &str,
        now: SystemTime,
        age: Duration,
        plan: bool,
    ) -> Result<()> {
        let file = open_regular(path, false)?;
        file.try_lock_shared().context("文件正被占用")?;
        let info = stamp(&file)?;
        if info.size > MAX_BYTES || !matches_contents(path, &file)? {
            return Ok(());
        }
        self.files += 1;
        self.bytes += info.size;
        if !old_enough(now, info.modified, age) {
            return Ok(());
        }
        // 在其他进程向标准输出交付期间，共享锁可读，但此文件还不能清理。
        drop(file);
        let file = open_regular(path, false)?;
        match file.try_lock() {
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(err) => return Err(err.into()),
            Ok(()) => {}
        }
        if stamp(&file)? == info {
            self.eligible += 1;
            self.eligible_bytes += info.size;
            if plan && self.items.len() < BATCH {
                self.items.push(Candidate {
                    file: name.into(),
                    stamp: fingerprint(&file, &info)?,
                });
                self.planned_bytes += info.size;
            }
        }
        Ok(())
    }
}

fn preview(dir: Option<&Path>, age: Duration, plan: bool) -> Result<Preview> {
    let mut result = Preview::default();
    let Some(dir) = dir else { return Ok(result) };
    let now = SystemTime::now();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(result),
        Err(err) => return Err(err.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if extension(&path).is_some() && entry.file_type()?.is_file() {
            let name = path.file_name().unwrap().to_str().unwrap();
            if let Err(err) = result.inspect(&path, name, now, age, plan) {
                result.failures.record(name, err);
            }
        }
    }
    Ok(result)
}

fn remove(dir: &Path, item: &Candidate, age: Duration) -> Result<Option<u64>> {
    let path = dir.join(&item.file);
    match fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() => return Ok(None),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
        _ => {}
    }
    let file = open_regular(&path, false)?;
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(err) => return Err(err.into()),
        Ok(()) => {}
    }
    let info = stamp(&file)?;
    if !old_enough(SystemTime::now(), info.modified, age)
        || fingerprint(&file, &info)? != item.stamp
        || !matches_contents(&path, &file)?
    {
        return Ok(None);
    }
    Ok(remove_checked(&path, &info, file)?.then_some(info.size))
}

fn clean(dir: Option<&Path>, age: Duration) -> Result<Report> {
    let mut input = Vec::new();
    io::stdin().take(INPUT_LIMIT + 1).read_to_end(&mut input)?;
    ensure!(input.len() as u64 <= INPUT_LIMIT, "清理清单过大");
    let items: Vec<Candidate> = serde_json::from_slice(&input).context("需要先预览清理范围")?;
    ensure!((1..=BATCH).contains(&items.len()), "无效的清理清单");
    // 先校验整批输入，任何路径都不能离开固定缓存目录。
    for item in &items {
        let path = Path::new(&item.file);
        ensure!(
            extension(path).is_some()
                && path.file_name() == Some(path.as_os_str())
                && item.stamp.len() == 64
                && item.stamp.bytes().all(|b| b.is_ascii_hexdigit()),
            "无效的清理清单"
        );
    }
    let mut report = Report::default();
    let Some(dir) = dir else {
        report.skipped = items.len();
        return Ok(report);
    };
    for item in items {
        match remove(dir, &item, age) {
            Ok(Some(size)) => {
                report.removed += 1;
                report.bytes += size;
            }
            Ok(None) => report.skipped += 1,
            Err(err) => report.failures.record(&item.file, err),
        }
    }
    Ok(report)
}

fn reply(value: &impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value)?;
    out.flush()?;
    Ok(())
}

pub fn manage(args: &[String]) -> Result<()> {
    let dir = output_dir(false)?;
    let dir = dir.as_deref();
    if args == ["status"] {
        return reply(&preview(dir, MIN_AGE, false)?);
    }
    let [action, seconds] = args else {
        bail!("需要 --cache status、preview 秒数或 clean 秒数");
    };
    let age = Duration::from_secs(seconds.parse().context("无效的清理时间")?);
    ensure!(age >= MIN_AGE, "至少保留最近 60 秒的文件");
    match action.as_str() {
        "preview" => reply(&preview(dir, age, true)?),
        "clean" => reply(&clean(dir, age)?).context("清理已执行，发送回执失败，请重新查看缓存"),
        _ => bail!("无效的缓存命令"),
    }
}
