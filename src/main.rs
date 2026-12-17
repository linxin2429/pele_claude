use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::sync::Mutex;

use anyhow::{Context as _, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use rquickjs::{CatchResultExt, CaughtError, Context, Object, Runtime};
use serde_json::json;

mod cache;
mod cli;
mod export;
mod files;
mod theme;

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

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::other(error)
    }
}

fn read_source(input: impl Read) -> Result<String, Failure> {
    // UTF-8 每个 UTF-16 单元最多占 3 字节。先检查字节数，再解码，避免误报截断的多字节字符。
    let mut data = Vec::new();
    input
        .take(60_001)
        .read_to_end(&mut data)
        .context("无法读取 Mermaid 源码")?;
    if data.len() > 60_000 {
        return Err(Failure::invalid(anyhow!(
            "Mermaid input exceeds the 20000 character limit"
        )));
    }
    Ok(String::from_utf8(data).context("Mermaid 源码须为 UTF-8")?)
}

fn render(source: &str, theme: &theme::Theme) -> Result<Diagram, Failure> {
    let rt = Runtime::new().context("无法启动 QuickJS")?;
    rt.set_max_stack_size(4 * 1024 * 1024);
    rt.set_memory_limit(64 * 1024 * 1024);
    let context = Context::full(&rt).context("无法初始化 QuickJS")?;
    context
        .with(|ctx| {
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
        .map_err(Failure::invalid)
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

fn draw(diagram: Diagram) -> Result<Drawn> {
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

fn deliver(drawn: Drawn) -> Result<()> {
    cache::deliver(drawn.svg.as_bytes(), &drawn.png, |svg, png| {
        let response = json!({
            "type": drawn.kind, "width": drawn.width, "height": drawn.height,
            "png": STANDARD.encode(&drawn.png), "url": svg.url.as_str(),
            "pngUrl": png.url.as_str(), "warning": drawn.warning,
            "svgSha256": svg.hash, "pngSha256": png.hash,
        });
        let mut out = io::stdout().lock();
        serde_json::to_writer(&mut out, &response)?;
        out.flush()?;
        Ok(())
    })
}

fn run() -> Result<(), Failure> {
    let args = std::env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| Failure::other(anyhow!("命令参数必须为 UTF-8")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    match args.as_slice() {
        [flag, path] if flag == "--save" => return Ok(export::save(path)?),
        [flag, rest @ ..] if flag == "--cache" => return Ok(cache::manage(rest)?),
        [flag, rest @ ..] if flag == "--cli" => return cli::run(rest),
        [flag, ..] if !matches!(flag.as_str(), "--theme" | "--theme-json" | "--load-theme") => {
            return cli::run(&args);
        }
        _ => {}
    }
    let Some(theme) = theme::from_args(&args)? else {
        return Ok(());
    };
    let source = read_source(io::stdin().lock())?;
    let drawn = draw(render(&source, &theme)?).map_err(Failure::invalid)?;
    Ok(deliver(drawn)?)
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
