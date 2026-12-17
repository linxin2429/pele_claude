use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

type Colors = BTreeMap<String, String>;
const MAX_BYTES: usize = 16 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CustomTheme {
    name: String,
    base: String,
    colors: Colors,
    #[serde(default)]
    transparent: bool,
}

#[derive(Serialize, Default)]
pub struct Theme {
    colors: Colors,
    transparent: bool,
}

fn read_theme(path: &str) -> Result<String> {
    let path = match path.strip_prefix("~/") {
        Some(relative) => std::env::home_dir()
            .context("找不到用户目录")?
            .join(relative),
        None => PathBuf::from(path),
    };
    ensure!(
        path.extension().is_some_and(|ext| ext == "json"),
        "需要 .json 文件"
    );
    // 在同一文件描述符上检查和读取，避免路径替换和命名管道阻塞。
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).context("无法打开主题文件")?;
    ensure!(file.metadata()?.is_file(), "主题必须是普通文件");
    let mut data = String::new();
    file.take(MAX_BYTES as u64 + 1).read_to_string(&mut data)?;
    Ok(data)
}

fn parse(data: &str, presets: &BTreeMap<String, Colors>) -> Result<CustomTheme> {
    ensure!(data.len() <= MAX_BYTES, "主题超过 16 KiB");
    let theme: CustomTheme = serde_json::from_str(data).context("主题 JSON 格式错误")?;
    let name = &theme.name;
    ensure!(
        name.len() <= 32
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "主题名限 1 到 32 位小写字母、数字和短横线，以字母开头"
    );
    ensure!(
        !presets.contains_key(name)
            && !matches!(name.as_str(), "list" | "load" | "remove" | "source"),
        "主题名与内置主题或命令冲突"
    );
    ensure!(presets.contains_key(&theme.base), "未知基础主题");
    for (key, value) in &theme.colors {
        ensure!(
            presets.values().any(|palette| palette.contains_key(key)),
            "未知的 Pele 变量 {key}"
        );
        if key == "--pele-radius" {
            ensure!(
                value.strip_suffix("px").is_some_and(|n| n.len() <= 2
                    && n.bytes().all(|b| b.is_ascii_digit())
                    && n.parse::<u8>().is_ok_and(|v| v <= 32)),
                "圆角须在 0px 到 32px 之间"
            );
        } else {
            ensure!(
                value.len() == 7
                    && value.starts_with('#')
                    && value[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                "{key} 需要 #RRGGBB 颜色"
            );
        }
    }
    Ok(theme)
}

pub fn from_args() -> Result<Option<Theme>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return Ok(Some(Theme::default()));
    }
    let mut presets: BTreeMap<String, Colors> =
        serde_json::from_str(include_str!("../palettes/builtins.json"))?;
    // native 的空色板让 Pele 决定默认值。light 是旧命令和主题文件中的别名。
    presets.insert("light".to_owned(), presets["native"].clone());
    let [flag, arg] = args.as_slice() else {
        bail!("需要 --theme 名称、--theme-json JSON 或 --load-theme 文件");
    };
    match flag.as_str() {
        "--load-theme" => {
            let theme = parse(&read_theme(arg)?, &presets)?;
            serde_json::to_writer(io::stdout().lock(), &theme)?;
            Ok(None)
        }
        "--theme" => Ok(Some(Theme {
            colors: presets.remove(arg).context("未知内置主题")?,
            transparent: false,
        })),
        "--theme-json" => {
            let theme = parse(arg, &presets)?;
            let mut colors = presets.remove(&theme.base).context("未知基础主题")?;
            colors.extend(theme.colors);
            Ok(Some(Theme {
                colors,
                transparent: theme.transparent,
            }))
        }
        _ => bail!("未知主题参数"),
    }
}
