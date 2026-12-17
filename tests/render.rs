use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::tiny_skia::Pixmap;
use serde_json::Value;
use url::Url;

fn invoke(dir: &Path, source: &str, output: Stdio) -> Output {
    invoke_with(dir, source, output, &[])
}

fn invoke_with(dir: &Path, source: &str, output: Stdio, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pele-render"))
        .args(args)
        .current_dir(dir)
        .env("TMPDIR", dir)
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
    let path = Url::parse(result["url"].as_str().unwrap())
        .unwrap()
        .to_file_path()
        .unwrap();
    let parent = path.parent().unwrap();
    assert_eq!(parent.parent(), Some(dir.path()));
    for entry in [&path as &Path, parent] {
        assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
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
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains(error), "{stderr}");
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
#[cfg(target_os = "linux")]
fn failed_delivery_removes_temporary_svg() {
    let dir = tempfile::tempdir().unwrap();
    let full = fs::File::create("/dev/full").unwrap();
    let out = invoke(dir.path(), "graph LR\n A-->B", full.into());
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("os error 28"));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
