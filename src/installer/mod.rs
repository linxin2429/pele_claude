use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

#[path = "../rename.rs"]
mod atomic;
mod inventory;
mod probe;

use inventory::{Backup, Plugin, Tree, directory_id, version};
use probe::probe;

const PLUGIN: &str = "pele-mermaid";

fn ensure_dir(path: &Path) -> Result<()> {
    if let Err(err) = fs::DirBuilder::new().mode(0o700).create(path)
        && err.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(err.into());
    }
    directory_id(path)?;
    Ok(())
}

fn assemble(stage: &Path, previous: Option<Backup>) -> Result<()> {
    let renderer = std::env::current_exe()?.with_file_name("pele-render");
    let status = Command::new("sh")
        .arg("scripts/stage.sh")
        .arg(stage)
        .arg(renderer)
        .status()
        .context("无法启动暂存脚本")?;
    ensure!(status.success(), "暂存插件失败 {status}");
    inventory::record(stage, previous)
}

fn restore(old: &Plugin, backups: &Path, stage: &Path) -> Result<()> {
    let saved = old
        .previous
        .as_ref()
        .context("没有可回滚的上一版源码安装")?;
    let name = Path::new(&saved.directory);
    ensure!(
        saved.directory.starts_with("previous-") && name.file_name() == Some(name.as_os_str()),
        "备份名称无效"
    );
    let path = backups.join(name);
    let previous =
        Plugin::open(&path).with_context(|| format!("无法读取备份 {}", path.display()))?;
    ensure!(
        previous.tree.digest()? == saved.digest,
        "备份已变化，未替换当前安装"
    );
    ensure!(
        version(&previous.version)? < version(&old.version)?,
        "备份版本必须低于当前版本"
    );
    previous.copy_into(&path, stage, true)?;
    previous.tree.check(&path)
}

fn discard(path: &Path, candidate: &Tree) -> Result<()> {
    candidate.check(path)?;
    Ok(fs::remove_dir_all(path)?)
}

fn activate(
    dest: &Path,
    slot: &Path,
    current: Option<&Tree>,
    candidate: &Tree,
    start: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let exchange = current.is_some();
    if let Err(err) = atomic::rename(slot, dest, exchange) {
        let mut error = anyhow::Error::new(err).context("无法原子安装，未覆盖目标");
        if let Err(cleanup) = discard(slot, candidate) {
            error = error.context(format!("请核对暂存目录 {} · {cleanup:#}", slot.display()));
        }
        return Err(error);
    }
    let check = || -> Result<()> {
        if let Some(original) = current {
            original.check(slot)?;
        }
        candidate.check(dest)
    };
    if let Err(err) = check().and_then(|()| start()).and_then(|()| check()) {
        let revert = || -> Result<()> {
            ensure!(
                directory_id(dest)? == candidate.id(),
                "安装目录已再次被替换"
            );
            atomic::rename(dest, slot, exchange)?;
            discard(slot, candidate)
        };
        if let Err(recovery) = revert() {
            return Err(err.context(format!(
                "恢复时遇到变化，请核对 {} 和 {} · {recovery:#}",
                dest.display(),
                slot.display()
            )));
        }
        return Err(err.context("安装后核对失败，已恢复安装前状态"));
    }
    Ok(())
}

fn install(action: &str, root: &Path) -> Result<()> {
    ensure!(
        matches!(action, "install" | "upgrade" | "rollback"),
        "需要 install、upgrade 或 rollback"
    );
    if action == "install" {
        fs::create_dir_all(root)?;
    }
    let root = root.canonicalize()?;
    let skills = root.join("skills");
    if action == "install" {
        ensure_dir(&skills)?;
    }
    let guard = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&skills)
        .context("无法打开 skills 目录")?;
    guard
        .try_lock()
        .context("另一项源码安装正在运行或目录无法锁定")?;
    let dest = skills.join(PLUGIN);
    let old = if action == "install" {
        match fs::symlink_metadata(&dest) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
            Ok(_) => bail!("已存在同名插件，未覆盖 {}", dest.display()),
        }
    } else {
        let old = Plugin::open(&dest).context("无法确认已安装的插件")?;
        if action == "upgrade" {
            ensure!(
                version(&old.version)? < version(env!("CARGO_PKG_VERSION"))?,
                "升级版本 {} 须高于当前版本 {}",
                env!("CARGO_PKG_VERSION"),
                old.version
            );
        }
        Some(old)
    };
    let backups = root.join("backups");
    ensure_dir(&backups)?;
    let backups = backups.join(PLUGIN);
    ensure_dir(&backups)?;
    let stage = tempfile::Builder::new()
        .prefix("previous-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&backups)?;
    let slot = stage.path().to_owned();
    if action == "rollback" {
        restore(old.as_ref().unwrap(), &backups, &slot)?;
    } else {
        let previous = if let Some(old) = &old {
            Some(Backup {
                directory: slot.file_name().unwrap().to_str().unwrap().to_owned(),
                digest: old.tree.digest()?,
            })
        } else {
            None
        };
        assemble(&slot, previous)?;
    }
    if let Some(old) = &old {
        old.copy_into(&dest, &slot, false)?;
    }
    let new = Plugin::open(&slot)?;
    if let Some(old) = &old {
        old.check_extras(&new.tree)?;
    }
    probe(&slot, &new.version).context("暂存版启动检查失败")?;
    let held = guard.metadata()?;
    ensure!(
        directory_id(&skills)? == (held.dev(), held.ino()),
        "skills 目录已被替换"
    );
    if let Some(original) = &old {
        original.tree.check(&dest)?;
    }
    // 交换成功的瞬间，暂存路径变成旧安装。先撤销 TempDir 的自动递归删除。
    let slot = stage.keep();
    new.tree.check(&slot)?;
    activate(
        &dest,
        &slot,
        old.as_ref().map(|plugin| &plugin.tree),
        &new.tree,
        || probe(&dest, &new.version),
    )?;
    let mut out = io::stdout().lock();
    let report = (|| -> io::Result<()> {
        if let Some(old) = old {
            writeln!(out, "已备份 {} 至 {}", old.version, slot.display())?;
        }
        writeln!(
            out,
            "已安装 Pele Mermaid {} 至 {}",
            new.version,
            dest.display()
        )?;
        out.flush()
    })();
    report.with_context(|| format!("已安装到 {}，发送回执失败，请先核对版本", dest.display()))
}

pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().context("缺少操作")?;
    let root = PathBuf::from(args.next().context("缺少配置目录")?);
    ensure!(
        args.next().is_none() && !root.as_os_str().is_empty(),
        "安装参数无效"
    );
    install(action.to_str().context("操作须为 UTF-8")?, &root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(path: &Path, value: &str) -> Tree {
        fs::create_dir(path).unwrap();
        fs::write(path.join("data"), value).unwrap();
        Tree::scan(path).unwrap()
    }

    #[test]
    fn exchange_rechecks_target_identity_before_running_the_new_code() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("active");
        let slot = temp.path().join("backup");
        let old = folder(&dest, "same");
        let staged = folder(&slot, "new");
        // 最后一次核对后、原子交换前，用户换上了字节完全相同的新目录。
        let moved = temp.path().join("moved");
        fs::rename(&dest, &moved).unwrap();
        let replacement = folder(&dest, "same");
        let error = activate(&dest, &slot, Some(&old), &staged, || {
            panic!("不能启动新插件")
        });
        assert!(error.unwrap_err().to_string().contains("已恢复"));
        old.check(&moved).unwrap();
        replacement.check(&dest).unwrap();
        assert!(!slot.exists());
    }

    #[test]
    fn first_install_does_not_overwrite_a_late_arrival_or_leave_a_broken_plugin() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("active");
        let slot = temp.path().join("backup");
        let staged = folder(&slot, "new");
        let winner = folder(&dest, "occupant");
        assert!(activate(&dest, &slot, None, &staged, || panic!("不应执行")).is_err());
        winner.check(&dest).unwrap();
        assert!(!slot.exists());
        fs::rename(&dest, temp.path().join("user")).unwrap();
        let retry = folder(&slot, "new");
        let error = activate(&dest, &slot, None, &retry, || bail!("startup"));
        assert!(format!("{:#}", error.unwrap_err()).contains("startup"));
        assert!(!dest.exists() && !slot.exists());
    }

    #[test]
    fn late_startup_failure_cannot_overwrite_a_newer_installation() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("active");
        let slot = temp.path().join("backup");
        let old = folder(&dest, "old");
        let staged = folder(&slot, "new");
        let moved = temp.path().join("moved");
        let error = activate(&dest, &slot, Some(&old), &staged, || {
            fs::rename(&dest, &moved)?;
            folder(&dest, "latest");
            bail!("启动时外部替换")
        });
        let message = format!("{:#}", error.unwrap_err());
        assert!(message.contains("启动时外部替换") && message.contains(slot.to_str().unwrap()));
        assert_eq!(fs::read_to_string(dest.join("data")).unwrap(), "latest");
        old.check(&slot).unwrap();
        staged.check(&moved).unwrap();
    }
}
