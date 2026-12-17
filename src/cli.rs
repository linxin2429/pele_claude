use std::io::{self, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};

use crate::{Failure, draw, export, files, read_source, render, theme};

const USAGE: &str = "用法
  pele render 输入.mmd -o 输出.svg|输出.png [--theme 名称]
  pele check 输入.mmd
  pele themes
  pele --version

使用 UTF-8 文件。输出目录须已存在，不覆盖已有文件。
退出码 0 成功，1 参数或环境错误，2 图表错误。";

enum Target {
    Check,
    Svg(PathBuf),
    Png(PathBuf),
}

fn options(command: &str, mut args: &[String]) -> Result<(Target, theme::Theme)> {
    if command == "check" && args.is_empty() {
        return Ok((Target::Check, theme::Theme::default()));
    }
    ensure!(command == "render", USAGE);
    let mut dest = None;
    let mut palette = None;
    while let [flag, value, rest @ ..] = args {
        match flag.as_str() {
            "-o" if dest.is_none() => dest = Some(files::path(value)?),
            "--theme" if palette.is_none() => palette = theme::from_args(&args[..2])?,
            _ => bail!(USAGE),
        }
        args = rest;
    }
    ensure!(args.is_empty(), USAGE);
    let dest = dest.context("需要用 -o 指定 .svg 或 .png 输出文件")?;
    let target = match export::extension(&dest).as_str() {
        "svg" => Target::Svg(dest),
        "png" => Target::Png(dest),
        _ => bail!("输出文件扩展名须为 .svg 或 .png"),
    };
    Ok((target, palette.unwrap_or_default()))
}

fn print(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")?;
    out.flush()?;
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), Failure> {
    let (source, target, palette) = match args {
        [] => return Ok(print(USAGE)?),
        [flag] if matches!(flag.as_str(), "-h" | "--help" | "help") => return Ok(print(USAGE)?),
        [flag] if flag == "--version" => {
            return Ok(print(concat!("pele ", env!("CARGO_PKG_VERSION")))?);
        }
        [cmd] if cmd == "themes" => return Ok(print(&theme::names()?.join("\n"))?),
        [cmd, source, rest @ ..] => {
            let (target, theme) = options(cmd, rest)?;
            (files::path(source)?, target, theme)
        }
        _ => return Err(anyhow::anyhow!(USAGE).into()),
    };
    let file = files::input(&source).with_context(|| format!("无法打开 {}", source.display()))?;
    let diagram = render(&read_source(file)?, &palette)?;
    // 校验及 SVG 输出都在初始化系统字体、解析 SVG 和创建像素缓冲区之前完成。
    match target {
        Target::Check => {}
        Target::Svg(path) => export::write_new(&path, diagram.svg.as_bytes())?,
        Target::Png(path) => {
            let drawn = draw(diagram).map_err(Failure::invalid)?;
            export::write_new(&path, &drawn.png)?;
            if let Some(warning) = drawn.warning {
                eprintln!("Pele · {warning}");
            }
        }
    }
    Ok(())
}
