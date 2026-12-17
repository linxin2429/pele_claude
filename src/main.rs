use std::fs::{OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use anyhow::{Context as _, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};
use rquickjs::{CatchResultExt, CaughtError, Context, Object, Runtime};
use serde_json::json;
use url::Url;

mod theme;

struct Diagram {
    kind: String,
    svg: String,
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

fn rasterize(svg: &str) -> Result<(f32, f32, Vec<u8>)> {
    let options = usvg::Options {
        font_size: 16.0,
        ..Default::default()
    };
    let fonts = usvg::FontdbResolver::system();
    let resolvers = usvg::Resolvers {
        font: &fonts,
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

fn main() -> Result<()> {
    let Some(theme) = theme::from_args()? else {
        return Ok(());
    };
    // UTF-8 每个 UTF-16 编码单元最多占 3 字节，精确字符限制由 Pele 检查。
    let mut source = String::new();
    io::stdin().take(60_001).read_to_string(&mut source)?;
    ensure!(
        source.len() <= 60_000,
        "Mermaid input exceeds the 20000 character limit"
    );
    let diagram = render(&source, &theme)?;
    let (width, height, png) = rasterize(&diagram.svg)?;

    let dir = tempfile::Builder::new()
        .prefix("pele-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let path = dir.path().join("diagram.svg");
    let url = Url::from_file_path(&path).map_err(|_| anyhow!("临时目录必须是绝对路径"))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(diagram.svg.as_bytes())?;
    let response = json!({
        "type": diagram.kind, "width": width, "height": height,
        "png": STANDARD.encode(png), "url": url.as_str(),
    });
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &response)?;
    out.flush()?;
    // 只有接收方成功拿到结果后才保留 SVG，其余路径由 TempDir 清理。
    let _ = dir.keep();
    Ok(())
}
