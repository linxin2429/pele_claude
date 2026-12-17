use std::collections::BTreeSet;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use rquickjs::{CatchResultExt, CaughtError, Context, Object, Runtime};
use serde_json::json;
use sha2::{Digest, Sha256};
use url::Url;

mod theme;

// 目录中最多保留的输出文件数，约 64 张图的 SVG 和 PNG。
const KEEP_FILES: usize = 128;
// 刚写入的文件可能属于仍在交付的其他进程，清理时跳过。
const MIN_AGE: Duration = Duration::from_secs(60);

struct Diagram {
    kind: String,
    svg: String,
}

struct Drawn {
    kind: String,
    svg: String,
    width: f32,
    height: f32,
    png: Vec<u8>,
    warning: Option<String>,
}

/// 区分由图本身决定的失败（退出码 2）和运行环境的失败（退出码 1）。
struct Failure {
    code: u8,
    error: anyhow::Error,
}

impl Failure {
    fn invalid(error: anyhow::Error) -> Self {
        Self { code: 2, error }
    }

    fn other(error: anyhow::Error) -> Self {
        Self { code: 1, error }
    }
}

fn render(source: &str, theme: &theme::Theme) -> Result<Diagram> {
    let rt = Runtime::new()?;
    rt.set_max_stack_size(4 * 1024 * 1024);
    rt.set_memory_limit(64 * 1024 * 1024);
    let context = Context::full(&rt)?;
    context.with(|ctx| {
        // 源码只作为字符串交给 Pele，不能拼接进执行的脚本。
        ctx.globals().set("source", source)?;
        ctx.globals()
            .set("themeJson", serde_json::to_string(theme)?)?;
        let data: Object = ctx
            .eval(concat!(
                include_str!("../vendor/pele/pele.global.js"),
                "\n",
                include_str!("render.js")
            ))
            .catch(&ctx)
            .map_err(|err| match &err {
                CaughtError::Exception(e) => {
                    anyhow!(e.message().unwrap_or_else(|| err.to_string()))
                }
                _ => anyhow!("{err}"),
            })?;
        Ok(Diagram {
            kind: data.get("type")?,
            svg: data.get("svg")?,
        })
    })
}

#[derive(Default)]
struct Missing {
    no_font: bool,
    chars: BTreeSet<char>,
}

/// 记录没有可用字体的文字。usvg 找不到字体时直接跳过这些字符，PNG 中只留空白。
struct Fonts<R> {
    inner: R,
    missing: Mutex<Missing>,
}

impl<R: usvg::FontResolver> Fonts<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            missing: Mutex::default(),
        }
    }

    fn warning(&self) -> Option<String> {
        let missing = self.missing.lock().unwrap();
        if missing.no_font {
            return Some("找不到可用字体，PNG 中的文字未绘制".to_owned());
        }
        if missing.chars.is_empty() {
            return None;
        }
        let sample: String = missing.chars.iter().take(8).collect();
        Some(format!(
            "系统字体缺少「{sample}」等字符，PNG 中显示为空白。安装覆盖这些字符的字体（如 Noto Sans CJK）后重新渲染"
        ))
    }
}

fn is_invisible(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

impl<R: usvg::FontResolver> usvg::FontResolver for Fonts<R> {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        let key = self.inner.select_font(font);
        if key.is_none() {
            self.missing.lock().unwrap().no_font = true;
        }
        key
    }

    fn select_fallback(
        &self,
        c: char,
        font: &usvg::Font,
        used: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        let key = self.inner.select_fallback(c, font, used);
        if key.is_none() && !is_invisible(c) {
            self.missing.lock().unwrap().chars.insert(c);
        }
        key
    }

    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        self.inner.load(key)
    }
}

fn rasterize(svg: &str, fonts: &dyn usvg::FontResolver) -> Result<(f32, f32, Vec<u8>)> {
    let options = usvg::Options {
        font_size: 16.0,
        ..Default::default()
    };
    let resolvers = usvg::Resolvers {
        font: fonts,
        // 禁止 resvg 根据图中的路径读取本地文件。
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_str(svg, &options, &resolvers)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = (2048.0 / w.max(h)).min(2.0);
    let size = tree
        .size()
        .scale_by(scale)
        .context("SVG 尺寸无效")?
        .to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height()).context("PNG 尺寸无效")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let png = pixmap.encode_png()?;
    ensure!(
        png.len() <= 2 * 1024 * 1024,
        "PNG 超出 Claude Code 的 2 MiB 限制"
    );
    Ok((w, h, png))
}

fn draw(source: &str, theme: &theme::Theme) -> Result<Drawn> {
    // UTF-8 每个 UTF-16 编码单元最多占 3 字节，精确字符限制由 Pele 检查。
    ensure!(
        source.len() <= 60_000,
        "Mermaid input exceeds the 20000 character limit"
    );
    let diagram = render(source, theme)?;
    let fonts = Fonts::new(usvg::FontdbResolver::system());
    let (width, height, png) = rasterize(&diagram.svg, &fonts)?;
    Ok(Drawn {
        kind: diagram.kind,
        svg: diagram.svg,
        width,
        height,
        png,
        warning: fonts.warning(),
    })
}

/// 返回本用户专用的输出目录。系统临时目录可能被其他用户共享，须确认归属和权限。
#[cfg(unix)]
fn output_dir() -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    // SAFETY: geteuid 没有前置条件，也不会失败。
    let uid = unsafe { libc::geteuid() };
    let dir = std::env::temp_dir().join(format!("pele-{uid}"));
    create_dir(DirBuilder::new().mode(0o700), &dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.file_type().is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0,
        "{} 不是当前用户独占的目录",
        dir.display()
    );
    Ok(dir)
}

/// Windows 的临时目录位于用户目录下，由系统 ACL 限定为当前用户可访问。
#[cfg(windows)]
fn output_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join("pele");
    create_dir(&DirBuilder::new(), &dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(meta.file_type().is_dir(), "{} 不是普通目录", dir.display());
    Ok(dir)
}

fn create_dir(builder: &DirBuilder, dir: &Path) -> Result<()> {
    match builder.create(dir) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => {
            Err(err).with_context(|| format!("无法创建 {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// 按内容哈希命名文件。已有同名文件时内容必然相同，只刷新修改时间供清理排序，
/// 不覆盖可能正被其他程序打开的文件。返回路径和是否由本次新建。
fn publish(dir: &Path, data: &[u8], ext: &str) -> Result<(PathBuf, bool)> {
    let path = dir.join(format!("{}.{ext}", hex(&Sha256::digest(data)[..16])));
    if let Ok(file) = fs::File::options().append(true).open(&path) {
        let _ = file.set_modified(SystemTime::now());
        return Ok((path, false));
    }
    // 先写临时文件再改名，其他进程不会读到写了一半的文件。
    let mut file = tempfile::Builder::new().prefix(".tmp-").tempfile_in(dir)?;
    file.write_all(data)?;
    match file.persist_noclobber(&path) {
        Ok(_) => Ok((path, true)),
        // 另一个进程刚写入了同一内容。
        Err(err) if path.is_file() => {
            drop(err);
            Ok((path, false))
        }
        Err(err) => Err(err.error.into()),
    }
}

/// 删除本次新建的文件，保留其他进程已在使用的同名文件。
fn discard(files: &[(PathBuf, bool)]) {
    for (path, created) in files {
        if *created {
            let _ = fs::remove_file(path);
        }
    }
}

/// 按修改时间保留最新的输出文件。清理失败不影响本次结果。
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let meta = entry.metadata().ok()?;
            meta.is_file()
                .then_some(())
                .and(meta.modified().ok())
                .map(|modified| (modified, entry.path()))
        })
        .collect();
    if files.len() <= KEEP_FILES {
        return;
    }
    files.sort_unstable_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    let now = SystemTime::now();
    for (modified, path) in files.into_iter().skip(KEEP_FILES) {
        if now.duration_since(modified).is_ok_and(|age| age >= MIN_AGE) {
            let _ = fs::remove_file(path);
        }
    }
}

fn file_url(path: &Path) -> Result<Url> {
    Url::from_file_path(path).map_err(|_| anyhow!("临时目录必须是绝对路径"))
}

fn deliver(drawn: Drawn) -> Result<()> {
    let dir = output_dir()?;
    let svg = publish(&dir, drawn.svg.as_bytes(), "svg")?;
    let png = match publish(&dir, &drawn.png, "png") {
        Ok(png) => png,
        Err(err) => {
            discard(&[svg]);
            return Err(err);
        }
    };
    let sent = (|| -> Result<()> {
        let response = json!({
            "type": drawn.kind, "width": drawn.width, "height": drawn.height,
            "png": STANDARD.encode(&drawn.png), "url": file_url(&svg.0)?.as_str(),
            "pngUrl": file_url(&png.0)?.as_str(), "warning": drawn.warning,
        });
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &response)?;
        out.flush()?;
        Ok(())
    })();
    // 只有接收方成功拿到结果后才保留本次新建的文件。
    if let Err(err) = sent {
        discard(&[svg, png]);
        return Err(err);
    }
    prune(&dir);
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn run() -> Result<(), Failure> {
    let Some(theme) = theme::from_args().map_err(Failure::other)? else {
        return Ok(());
    };
    let mut source = String::new();
    io::stdin()
        .take(60_001)
        .read_to_string(&mut source)
        .map_err(|err| Failure::other(err.into()))?;
    let drawn = draw(&source, &theme).map_err(Failure::invalid)?;
    deliver(drawn).map_err(Failure::other)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure { code, error }) => {
            eprintln!("Error: {error:?}");
            ExitCode::from(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_text_without_any_font() {
        let fonts = Fonts::new(usvg::FontdbResolver::default());
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><text y="15">A</text></svg>"#;
        rasterize(svg, &fonts).unwrap();
        assert!(fonts.warning().unwrap().contains("找不到可用字体"));
    }

    #[test]
    fn ignores_svg_without_text() {
        let fonts = Fonts::new(usvg::FontdbResolver::default());
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="10" height="10"/></svg>"#;
        rasterize(svg, &fonts).unwrap();
        assert_eq!(fonts.warning(), None);
    }
}
