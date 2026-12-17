use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rquickjs::{CatchResultExt, Module, Runtime};
use serde_json::Value;
use url::Url;

use super::inventory::{RECEIPT, version};

fn read(mut file: File, limit: u64) -> Result<Vec<u8>> {
    file.rewind()?;
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "启动检查文件过大");
    Ok(data)
}

fn verify_hooks(plugin: &Path, current: bool) -> Result<()> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(16 * 1024 * 1024);
    let context = rquickjs::Context::full(&rt)?;
    context.with(|ctx| {
        let names: &[&str] = if current {
            &["diagrams.js", "cache.js", "register.js"]
        } else {
            &["register.js"]
        };
        for &name in names {
            let source = read(File::open(plugin.join("hooks").join(name))?, 256 * 1024)?;
            // 只编译模块，不执行插件代码。宿主 API 的校验由 claude plugin validate 负责。
            Module::declare(ctx.clone(), name, source)
                .catch(&ctx)
                .map_err(|err| anyhow!("钩子 {name} 无法加载 · {err}"))?;
        }
        Ok(())
    })
}

fn launch(root: &Path, exe: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut source = tempfile::tempfile_in(root)?;
    source.write_all(input)?;
    source.rewind()?;
    let out = tempfile::tempfile_in(root)?;
    let err = tempfile::tempfile_in(root)?;
    let mut child = Command::new(exe)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("TMPDIR", root)
        .current_dir(root)
        .stdin(source)
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .spawn()
        .with_context(|| format!("无法启动 {}", exe.display()))?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(10) {
            let killed = child.kill();
            child.wait()?;
            killed?;
            bail!("启动检查超时 {}", exe.display());
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if !status.success() {
        let message = read(err, 16 * 1024)?;
        bail!(
            "启动检查失败 {} {status} · {}",
            exe.display(),
            String::from_utf8_lossy(&message)
        );
    }
    read(out, 4 * 1024 * 1024)
}

fn image(data: &Value, key: &str, root: &Path) -> Result<Vec<u8>> {
    let url = Url::parse(data[key].as_str().context("渲染结果缺少图片链接")?)?;
    let path = url
        .to_file_path()
        .map_err(|_| anyhow!("不是本地图片链接"))?
        .canonicalize()?;
    ensure!(
        path.starts_with(root) && path.is_file(),
        "启动检查图片不在临时目录中"
    );
    read(File::open(path)?, 2 * 1024 * 1024)
}

// 暂存时和替换后都从插件入口实际启动。检查用的图片不占用现有会话的磁盘缓存。
pub fn probe(plugin: &Path, expected: &str) -> Result<()> {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let root = temp.path().canonicalize()?;
    let current = plugin.join(RECEIPT).try_exists()?;
    verify_hooks(plugin, current)?;
    if current {
        let text = launch(&root, &plugin.join("bin/pele"), &["--version"], b"")?;
        ensure!(
            String::from_utf8(text)?.trim() == format!("pele {expected}"),
            "CLI 版本与插件不一致，期望 {expected}"
        );
    }
    let source = "flowchart LR\n A[安装检查] --> B[完成]\n";
    let result = launch(
        &root,
        &plugin.join("bin/pele-render"),
        &[],
        source.as_bytes(),
    )?;
    let data: Value = serde_json::from_slice(&result).context("启动检查未收到有效 JSON")?;
    let png = STANDARD.decode(data["png"].as_str().context("缺少 PNG")?)?;
    let svg = String::from_utf8(image(&data, "url", &root)?)?;
    ensure!(
        data["type"] == "flowchart"
            && svg.contains("安装检查")
            && png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "渲染器输出异常"
    );
    if current || version(expected)? >= [0, 5, 0] {
        ensure!(image(&data, "pngUrl", &root)? == png, "PNG 链接内容不符");
    }
    Ok(())
}
