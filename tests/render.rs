use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::tiny_skia::Pixmap;
use serde_json::Value;
use url::Url;

fn invoke(dir: &Path, source: &str, output: Stdio) -> Output {
    invoke_with(dir, source, output, &[])
}

fn invoke_with(dir: &Path, source: &str, output: Stdio, args: &[&str]) -> Output {
    // Unix 用 TMPDIR，Windows 用 TMP 和 TEMP 决定临时目录。
    let mut child = Command::new(env!("CARGO_BIN_EXE_pele-render"))
        .args(args)
        .current_dir(dir)
        .env("TMPDIR", dir)
        .env("TMP", dir)
        .env("TEMP", dir)
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(output)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[cfg(unix)]
fn output_dir(tmp: &Path) -> PathBuf {
    // SAFETY: geteuid 没有前置条件。
    tmp.join(format!("pele-{}", unsafe { libc::geteuid() }))
}

#[cfg(windows)]
fn output_dir(tmp: &Path) -> PathBuf {
    tmp.join("pele")
}

/// Unix 上只有所有者可访问。Windows 依赖用户目录的 ACL，只检查存在。
fn assert_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    #[cfg(windows)]
    assert!(path.exists());
}

fn file_path(url: &Value) -> PathBuf {
    Url::parse(url.as_str().unwrap())
        .unwrap()
        .to_file_path()
        .unwrap()
}

fn draw(source: &str) -> (Value, String) {
    draw_with(source, &[])
}

fn draw_with(source: &str, args: &[&str]) -> (Value, String) {
    let dir = tempfile::Builder::new()
        .prefix("pele test-")
        .tempdir()
        .unwrap();
    let out = invoke_with(dir.path(), source, Stdio::piped(), args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let path = file_path(&result["url"]);
    let png = file_path(&result["pngUrl"]);
    let parent = path.parent().unwrap();
    assert_eq!(parent, output_dir(dir.path()));
    assert_eq!(png.parent(), Some(parent));
    for entry in [&path as &Path, &png, parent] {
        assert_private(entry);
    }
    assert_eq!(
        fs::read(png).unwrap(),
        STANDARD.decode(result["png"].as_str().unwrap()).unwrap()
    );
    (result, fs::read_to_string(path).unwrap())
}

fn pixels(data: &Value) -> Pixmap {
    let bytes = STANDARD.decode(data["png"].as_str().unwrap()).unwrap();
    Pixmap::decode_png(&bytes).unwrap()
}

fn has_color(png: &Pixmap, color: &str) -> bool {
    let rgb = u32::from_str_radix(&color[1..], 16).unwrap();
    png.pixels()
        .iter()
        .any(|p| u32::from_be_bytes([0, p.red(), p.green(), p.blue()]) == rgb && p.alpha() == 255)
}

#[test]
fn matches_preview_palettes_in_svg_and_png() {
    let palettes: Value = serde_json::from_str(include_str!("../palettes/builtins.json")).unwrap();
    let preview = include_str!("../docs/previews/themes.html");
    for name in [
        "flexoki-light",
        "github",
        "gruvbox",
        "tokyo",
        "nord",
        "flexoki",
    ] {
        let section = preview
            .split_once(&format!(r#"<section id="{name}" style=""#))
            .unwrap()
            .1;
        let css = section.split_once('"').unwrap().0;
        let palette = palettes[name].as_object().unwrap();
        assert_eq!(css.split(';').count(), palette.len());
        for entry in css.split(';') {
            let (var, hex) = entry.split_once(':').unwrap();
            assert_eq!(palette[var], hex);
        }
        for (source, key) in [
            ("flowchart LR\n A[用户] --> B", "--pele-surface"),
            ("pie\n \"查询\" : 48\n \"提交\" : 27", "--pele-series-1"),
        ] {
            let (data, svg) = draw_with(source, &["--theme", name]);
            let png = pixels(&data);
            for var in ["--pele-bg", key] {
                let color = palette[var].as_str().unwrap();
                assert!(svg.contains(&format!(r#"fill="{color}""#)), "{name} {var}");
                assert!(has_color(&png, color), "{name} {var}");
            }
            assert!(!svg.contains("var("));
        }
    }
}

#[test]
fn native_and_legacy_light_are_unmodified_pele_defaults() {
    for (source, color) in [
        ("flowchart LR\n A[原生] --> B", "#f3f3f3"),
        ("pie\n \"查询\" : 48\n \"提交\" : 27", "#4c78a8"),
    ] {
        let (original, svg) = draw(source);
        assert!(svg.contains(r##"<rect width="100%" height="100%" fill="#fff"/>"##));
        assert!(has_color(&pixels(&original), "#ffffff"));
        assert!(svg.contains(&format!(r#"fill="{color}""#)));
        assert!(has_color(&pixels(&original), color));
        for name in ["native", "light"] {
            let (selected, selected_svg) = draw_with(source, &["--theme", name]);
            assert_eq!(svg, selected_svg, "{name}");
            assert_eq!(original["png"], selected["png"], "{name}");
        }
    }
}

#[test]
fn custom_themes_inherit_light_palettes_and_keep_overrides() {
    for (base, node) in [
        ("native", "#f3f3f3"),
        ("light", "#f3f3f3"),
        ("flexoki-light", "#f2f0e5"),
    ] {
        let custom = serde_json::json!({
            "name": "sky", "base": base, "colors": {"--pele-bg": "#e6f4ff"}
        });
        let (data, svg) = draw_with(
            "flowchart LR\n A --> B",
            &["--theme-json", &custom.to_string()],
        );
        let png = pixels(&data);
        for color in [node, "#e6f4ff"] {
            assert!(svg.contains(&format!(r#"fill="{color}""#)), "{base}");
            assert!(has_color(&png, color), "{base}");
        }
    }
}

#[test]
fn imported_snapshot_overrides_base_and_preserves_explicit_styles() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ocean blue.json");
    fs::write(&path, include_bytes!("../palettes/ocean.json")).unwrap();
    let out = invoke_with(
        dir.path(),
        "",
        Stdio::piped(),
        &["--load-theme", "ocean blue.json"],
    );
    assert!(out.status.success());
    fs::remove_file(path).unwrap();
    let snapshot = String::from_utf8(out.stdout).unwrap();
    let (data, svg) = draw_with(
        "flowchart LR\n A[用户] --> B\n style A fill:#ff0088",
        &["--theme-json", &snapshot],
    );
    let png = pixels(&data);
    assert!(svg.contains(r#"rx="4" style="fill:#ff0088;"#));
    for color in ["#102434", "#17384e", "#ff0088"] {
        assert!(svg.contains(color) && has_color(&png, color), "{color}");
    }
    let mut theme: Value = serde_json::from_str(&snapshot).unwrap();
    theme["transparent"] = true.into();
    let (data, svg) = draw_with(
        "pie\n \"查询\" : 48\n \"提交\" : 27",
        &["--theme-json", &theme.to_string()],
    );
    let png = pixels(&data);
    assert!(!svg.contains(r#"<rect width="100%""#));
    assert_eq!(png.pixels()[0].alpha(), 0);
    for color in ["#38bdf8", "#d08770"] {
        assert!(svg.contains(color) && has_color(&png, color));
    }
}

#[test]
fn rejects_bad_themes_before_rendering_or_persisting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.json");
    for (input, error) in [
        ("{", "JSON"),
        (r#"{"name":"github","base":"light","colors":{}}"#, "冲突"),
        (r#"{"name":"native","base":"light","colors":{}}"#, "冲突"),
        (r#"{"name":"source","base":"light","colors":{}}"#, "冲突"),
        (
            r#"{"name":"flexoki-light","base":"native","colors":{}}"#,
            "冲突",
        ),
        (r#"{"name":"demo","base":"absent","colors":{}}"#, "基础主题"),
        (
            r#"{"name":"demo","base":"nord","colors":{"--pele-font":"bad"}}"#,
            "未知",
        ),
        (
            r#"{"name":"demo","base":"nord","colors":{"--pele-bg":"url(file:///tmp/test)"}}"#,
            "颜色",
        ),
        (
            r#"{"name":"demo","base":"light","colors":{"--pele-radius":"99px"}}"#,
            "圆角",
        ),
        (&" ".repeat(16385), "16 KiB"),
    ] {
        fs::write(&path, input).unwrap();
        for args in [["--load-theme", "bad.json"], ["--theme-json", input]] {
            let out = invoke_with(dir.path(), "", Stdio::piped(), &args);
            assert!(!out.status.success() && out.stdout.is_empty());
            let stderr = String::from_utf8(out.stderr).unwrap();
            assert!(stderr.contains(error), "{stderr}");
        }
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn renders_chinese_flowchart_offline() {
    let (data, svg) =
        draw("flowchart LR\n A[用户] --> B[本地 SVG]\n click A \"https://example.com\"");
    assert_eq!(data["type"], "flowchart");
    assert!(svg.starts_with("<svg ") && svg.contains("pele-flowchart"));
    assert!(svg.contains("用户") && !svg.contains("example.com") && !svg.contains("<a "));
    let bytes = STANDARD.decode(data["png"].as_str().unwrap()).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let png = Pixmap::decode_png(&bytes).unwrap();
    assert_eq!(png.width() as f64, data["width"].as_f64().unwrap() * 2.0);
    assert_eq!(png.height() as f64, data["height"].as_f64().unwrap() * 2.0);
    assert!(png.pixels().iter().any(|p| p.red() < 80));
    assert!(png.pixels().iter().any(|p| p.red() == 243));
}

#[test]
fn preserves_label_text_and_escapes_xml() {
    let (data, svg) = draw("sequenceDiagram\n Alice->>Bob: var(--_fg) & hello");
    assert_eq!(data["type"], "sequence");
    assert!(svg.contains("var(--_fg) &amp; hello"));
}

#[test]
fn rejects_invalid_and_oversized_diagrams_without_files() {
    let dir = tempfile::tempdir().unwrap();
    for (input, error) in [
        (String::from("flowchart TD\n A["), "Parse error on line 2"),
        (format!("flowchart LR\n{}", "A".repeat(20000)), "limit"),
    ] {
        let out = invoke(dir.path(), &input, Stdio::piped());
        // 退出码 2 表示失败由图本身决定，钩子可以缓存。
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains(error), "{stderr}");
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
#[cfg(target_os = "linux")]
fn failed_delivery_removes_only_new_files() {
    let dir = tempfile::tempdir().unwrap();
    let fail = || {
        let full = File::create("/dev/full").unwrap();
        let out = invoke(dir.path(), "graph LR\n A-->B", full.into());
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("os error 28"));
    };
    fail();
    assert_eq!(output_dir(dir.path()).read_dir().unwrap().count(), 0);
    // 之前已交付的同一张图不受本次失败影响。
    assert!(
        invoke(dir.path(), "graph LR\n A-->B", Stdio::piped())
            .status
            .success()
    );
    fail();
    assert_eq!(output_dir(dir.path()).read_dir().unwrap().count(), 2);
}

#[test]
fn same_diagram_reuses_files_and_old_files_are_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let pele = output_dir(dir.path());
    fs::create_dir(&pele).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&pele, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let old = SystemTime::now() - Duration::from_secs(3600);
    let recent = SystemTime::now() - Duration::from_secs(5);
    for i in 0..140 {
        let file = File::create(pele.join(format!("old-{i}.svg"))).unwrap();
        // 前 5 个文件较新，未满 60 秒，不能被清理。
        file.set_modified(if i < 5 { recent } else { old }).unwrap();
    }
    let run = || {
        let out = invoke(dir.path(), "graph LR\n A-->B", Stdio::piped());
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let (first, second) = (run(), run());
    assert_eq!(first["url"], second["url"]);
    assert_eq!(first["pngUrl"], second["pngUrl"]);
    assert!(file_path(&first["url"]).exists() && file_path(&first["pngUrl"]).exists());
    assert_eq!(pele.read_dir().unwrap().count(), 128);
    for i in 0..5 {
        assert!(pele.join(format!("old-{i}.svg")).exists());
    }
}

#[test]
#[cfg(unix)]
fn refuses_shared_output_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let pele = output_dir(dir.path());
    fs::create_dir(&pele).unwrap();
    fs::set_permissions(&pele, fs::Permissions::from_mode(0o755)).unwrap();
    let out = invoke(dir.path(), "graph LR\n A-->B", Stdio::piped());
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("独占"));
    assert_eq!(pele.read_dir().unwrap().count(), 0);
}

#[test]
#[cfg(target_os = "linux")]
fn warns_about_characters_without_fonts() {
    // U+0378 是未分配码位，任何字体都不应包含。
    let (data, _) = draw("flowchart LR\n A[缺字 \u{0378}] --> B");
    let warning = data["warning"].as_str().unwrap();
    assert!(warning.contains('\u{0378}'), "{warning}");
    let (data, _) = draw("flowchart LR\n A[用户] --> B[本地 SVG]");
    assert!(data["warning"].is_null(), "{}", data["warning"]);
}
