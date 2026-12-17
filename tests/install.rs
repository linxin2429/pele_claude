#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn invoke(cwd: &Path, root: &Path, action: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pele-install"))
        .current_dir(cwd)
        .arg(action)
        .arg(root)
        .output()
        .unwrap()
}

fn run(root: &Path, action: &str) {
    let result = invoke(Path::new(env!("CARGO_MANIFEST_DIR")), root, action);
    assert!(result.status.success(), "{result:?}");
}

fn failure(root: &Path, action: &str, expected: &str) {
    let result = invoke(Path::new(env!("CARGO_MANIFEST_DIR")), root, action);
    assert!(!result.status.success(), "{result:?}");
    let message = String::from_utf8(result.stderr).unwrap();
    assert!(message.contains(expected), "{message}");
}

fn json_file(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn version(dir: &Path) -> Value {
    json_file(&dir.join(".claude-plugin/plugin.json"))["version"].clone()
}

fn installed(root: &Path) -> PathBuf {
    root.join("skills/pele-mermaid")
}

// 在没有 Git 历史的 CI 中构造一份低版本安装记录，渲染仍使用刚构建的真实二进制。
fn provision_old(root: &Path) -> PathBuf {
    run(root, "install");
    let dir = installed(root);
    let manifest = ".claude-plugin/plugin.json";
    let mut info = json_file(&dir.join(manifest));
    info["version"] = json!("0.1.0");
    fs::write(dir.join(manifest), info.to_string()).unwrap();
    fs::write(dir.join("bin/pele"), "#!/bin/sh\necho 'pele 0.1.0'\n").unwrap();
    let record = dir.join(".pele-install.json");
    let mut receipt = json_file(&record);
    receipt["version"] = json!("0.1.0");
    for name in [manifest, "bin/pele"] {
        let file = dir.join(name);
        let hash = format!("{:x}", Sha256::digest(fs::read(&file).unwrap()));
        receipt["managed"][name] = json!([file.metadata().unwrap().mode(), hash]);
    }
    fs::write(record, receipt.to_string()).unwrap();
    dir
}

#[test]
fn install_upgrade_rollback_and_retry_keep_user_files_and_external_settings() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("用户 配置");
    fs::create_dir(&root).unwrap();
    let settings = root.join("settings.json");
    let store = root.join("theme-snapshot");
    let setting = br#"{"pluginConfigs":{"pele-mermaid@skills-dir":{"showSource":false}}}"#;
    let theme = br#"{"current":"ocean","custom":[{"name":"ocean","base":"github"}]}"#;
    fs::write(&settings, setting).unwrap();
    fs::write(&store, theme).unwrap();
    let dir = provision_old(&root);
    assert_eq!(dir.metadata().unwrap().mode() & 0o077, 0);
    let before = dir.metadata().unwrap().ino();
    let custom = dir.join("palettes/用户新增.json");
    fs::write(&custom, "第一次").unwrap();
    failure(&root, "install", "未覆盖");
    failure(&root, "rollback", "没有可回滚");
    run(&root, "upgrade");
    assert_eq!(version(&dir), env!("CARGO_PKG_VERSION"));
    assert_eq!(fs::read_to_string(&custom).unwrap(), "第一次");
    let receipt = json_file(&dir.join(".pele-install.json"));
    let backup = root
        .join("backups/pele-mermaid")
        .join(receipt["previous"]["directory"].as_str().unwrap());
    assert_eq!(backup.metadata().unwrap().ino(), before);
    assert_eq!(version(&backup), "0.1.0");
    failure(&root, "upgrade", "须高于");
    fs::write(&custom, "升级后修改").unwrap();
    fs::write(backup.join("未知文件"), "修改备份").unwrap();
    failure(&root, "rollback", "备份已变化");
    assert_eq!(version(&dir), env!("CARGO_PKG_VERSION"));
    fs::remove_file(backup.join("未知文件")).unwrap();
    run(&root, "rollback");
    assert_eq!(version(&dir), "0.1.0");
    assert_eq!(fs::read_to_string(&custom).unwrap(), "升级后修改");
    run(&root, "upgrade");
    assert_eq!(version(&dir), env!("CARGO_PKG_VERSION"));
    assert_eq!(fs::read_to_string(&custom).unwrap(), "升级后修改");
    assert_eq!(
        fs::read_to_string(backup.join("palettes/用户新增.json")).unwrap(),
        "第一次"
    );
    assert_eq!(fs::read(settings).unwrap(), setting);
    assert_eq!(fs::read(store).unwrap(), theme);
}

#[cfg(target_os = "linux")]
#[test]
fn failed_install_receipt_leaves_the_validated_installation_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pele-install"))
        .arg("install")
        .arg(temp.path())
        .stdout(fs::File::create("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("发送回执失败"));
    assert_eq!(version(&installed(temp.path())), env!("CARGO_PKG_VERSION"));
    failure(temp.path(), "install", "未覆盖");
}

#[test]
fn refuses_foreign_directories_symlinks_managed_edits_and_simultaneous_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let dir = installed(root);
    let other = root.join("other");
    fs::create_dir_all(other.join(".claude-plugin")).unwrap();
    fs::write(
        other.join(".claude-plugin/plugin.json"),
        r#"{"name":"foreign","version":"0.1.0"}"#,
    )
    .unwrap();
    fs::create_dir(root.join("skills")).unwrap();
    symlink(&other, &dir).unwrap();
    failure(root, "install", "未覆盖");
    failure(root, "upgrade", "实际目录");
    assert!(dir.is_symlink());
    fs::remove_file(&dir).unwrap();
    fs::rename(&other, &dir).unwrap();
    failure(root, "upgrade", "不属于");
    fs::rename(&dir, &other).unwrap();
    let dir = provision_old(root);
    let lock = fs::File::open(root.join("skills")).unwrap();
    lock.lock().unwrap();
    failure(root, "upgrade", "目录无法锁定");
    drop(lock);
    symlink(&other, dir.join("extra")).unwrap();
    failure(root, "upgrade", "链接");
    fs::remove_file(dir.join("extra")).unwrap();
    let hooks = dir.join("hooks/register.js");
    fs::write(&hooks, "用户修改").unwrap();
    failure(root, "upgrade", "插件自带文件已修改");
    assert_eq!(fs::read_to_string(&hooks).unwrap(), "用户修改");
    assert_eq!(version(&dir), "0.1.0");
    assert_eq!(version(&other), "0.1.0");
}

#[test]
fn missing_staged_resource_and_post_install_startup_failure_restore_the_previous_plugin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("config");
    let dir = provision_old(&root);
    let before = dir.metadata().unwrap().ino();
    let src = Path::new(env!("CARGO_MANIFEST_DIR"));
    let project = temp.path().join("project");
    fs::create_dir_all(project.join("scripts")).unwrap();
    for path in [
        ".claude-plugin",
        "palettes",
        "vendor",
        "docs",
        "README.md",
        "LICENSE",
        "scripts/stage.sh",
    ] {
        symlink(src.join(path), project.join(path)).unwrap();
    }
    fs::create_dir(project.join("hooks")).unwrap();
    for file in fs::read_dir(src.join("hooks")).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), project.join("hooks").join(file.file_name())).unwrap();
    }
    let attempt = |expected: &str| {
        let result = invoke(&project, &root, "upgrade");
        assert!(!result.status.success(), "{result:?}");
        let reason = String::from_utf8(result.stderr).unwrap();
        assert!(reason.contains(expected), "{reason}");
        assert_eq!(dir.metadata().unwrap().ino(), before);
        assert_eq!(version(&dir), "0.1.0");
        assert_eq!(
            fs::read_dir(root.join("backups/pele-mermaid"))
                .unwrap()
                .count(),
            0
        );
    };
    attempt("暂存插件失败");
    fs::copy(
        src.join("scripts/pele-render.sh"),
        project.join("scripts/pele-render.sh"),
    )
    .unwrap();
    let register = project.join("hooks/register.js");
    fs::write(&register, "export function register(").unwrap();
    attempt("register.js 无法加载");
    fs::copy(src.join("hooks/register.js"), register).unwrap();
    // 暂存目录下正常运行，只有移入真正的 skills 目录后才拒绝启动。
    fs::write(
        project.join("scripts/pele-render.sh"),
        r#"#!/bin/sh
case "$0" in
    */skills/pele-mermaid/bin/pele-render) echo startup-failed >&2; exit 23 ;;
esac
exec "$(dirname "$0")/pele-render-$(uname -s)-$(uname -m)" "$@"
"#,
    )
    .unwrap();
    attempt("startup-failed");
    run(&root, "upgrade");
    assert_eq!(version(&dir), env!("CARGO_PKG_VERSION"));
}
