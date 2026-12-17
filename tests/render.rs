use std::fs::{self, File};
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::tiny_skia::Pixmap;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

fn invoke(dir: &Path, source: &str, output: Stdio) -> Output {
    invoke_with(dir, source, output, &[])
}

fn renderer(dir: &Path) -> Command {
    // Unix 用 TMPDIR，Windows 用 TMP 和 TEMP 决定临时目录。
    let mut command = Command::new(env!("CARGO_BIN_EXE_pele-render"));
    command
        .current_dir(dir)
        .env("TMPDIR", dir)
        .env("TMP", dir)
        .env("TEMP", dir)
        .env("PATH", "");
    command
}

fn invoke_with(dir: &Path, source: &str, output: Stdio, args: &[&str]) -> Output {
    let mut child = renderer(dir)
        .args(args)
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

fn cache_name(data: &[u8], ext: &str) -> String {
    format!("{:.32}.{ext}", format!("{:x}", Sha256::digest(data)))
}

fn rendered(dir: &Path, source: &str) -> Value {
    let out = invoke(dir, source, Stdio::piped());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn image_request(result: &Value, ext: &str) -> Value {
    let url = if ext == "svg" {
        &result["url"]
    } else {
        &result["pngUrl"]
    };
    let bytes = fs::read(file_path(url)).unwrap();
    let hash = format!("{:x}", Sha256::digest(bytes));
    assert_eq!(result[format!("{ext}Sha256")], hash);
    serde_json::json!({ "url": url, "sha256": hash })
}

fn save(dir: &Path, path: &str, request: &Value) -> Output {
    invoke_with(dir, &request.to_string(), Stdio::piped(), &["--save", path])
}

fn cache(dir: &Path, args: &[&str], batch: &Value) -> Value {
    let mut options = vec!["--cache"];
    options.extend_from_slice(args);
    let input = if batch.is_null() {
        String::new()
    } else {
        batch.to_string()
    };
    let output = invoke_with(dir, &input, Stdio::piped(), &options);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn set_age(path: &Path, seconds: u64) -> SystemTime {
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
    file.metadata().unwrap().modified().unwrap()
}

#[test]
fn cache_preview_is_read_only_and_confirmation_only_removes_the_original_batch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pele = output_dir(root);
    let status = || cache(root, &["status"], &Value::Null);
    assert_eq!(status()["files"], 0);
    assert!(!pele.exists());
    let first = rendered(root, "graph LR\n A-->B");
    let svg = file_path(&first["url"]);
    let png = file_path(&first["pngUrl"]);
    let bytes = svg.metadata().unwrap().len() + png.metadata().unwrap().len();
    let original = fs::read(&svg).unwrap();
    let exported = root.join(svg.file_name().unwrap());
    assert!(
        save(
            root,
            exported.to_str().unwrap(),
            &image_request(&first, "svg")
        )
        .status
        .success()
    );
    let other = pele.join("foreign.png");
    fs::write(&other, fs::read(&png).unwrap()).unwrap();
    set_age(&other, 7200);
    let recent = status();
    assert_eq!(recent["files"], 2);
    assert_eq!(recent["bytes"], bytes);
    assert_eq!(recent["eligible"], 0);
    let old = set_age(&svg, 7200);
    set_age(&png, 900);
    let preview = cache(root, &["preview", "3600"], &Value::Null);
    assert_eq!(preview["items"].as_array().unwrap().len(), 1, "{preview}");
    assert_eq!(preview["plannedBytes"], original.len());
    assert_eq!(svg.metadata().unwrap().modified().unwrap(), old);
    assert_eq!(fs::read(&svg).unwrap(), original);
    let confirm = |batch: &Value| cache(root, &["clean", "60"], batch);
    let both = cache(root, &["preview", "60"], &Value::Null);
    assert_eq!(both["eligible"], 2);
    assert_eq!(both["plannedBytes"], bytes);
    // 同名同内容同时间，但目录项已换成另一个对象。旧批次必须跳过。
    fs::rename(&svg, root.join("moved.svg")).unwrap();
    let new = rendered(root, "graph LR\n A-->B");
    assert_eq!(new["url"], first["url"]);
    File::options()
        .write(true)
        .open(&svg)
        .unwrap()
        .set_modified(old)
        .unwrap();
    // PNG 已被复用，另一个进程还生成了两张不在预览中的图。
    let second = rendered(root, "graph TD\n X-->Y-->Z");
    assert_ne!(second["pngUrl"], first["pngUrl"]);
    set_age(&file_path(&second["url"]), 7200);
    let skipped = confirm(&both["items"]);
    assert_eq!(skipped["skipped"], 2);
    assert_eq!(skipped["removed"], 0);
    assert_eq!(status()["files"], 4);
    assert_eq!(fs::read(&svg).unwrap(), original);
    let batch = cache(root, &["preview", "3600"], &Value::Null);
    assert_eq!(batch["eligible"], 2);
    let result = cache(root, &["clean", "3600"], &batch["items"]);
    assert_eq!(result["removed"], 2);
    assert_eq!(result["bytes"], batch["plannedBytes"]);
    assert_eq!(result["failures"]["count"], 0);
    assert_eq!(status()["files"], 2);
    assert!(png.is_file() && other.is_file() && !svg.exists());
    assert_eq!(confirm(&batch["items"])["removed"], 0);
    assert_eq!(fs::read(&exported).unwrap(), original);
}

#[test]
fn cache_clean_rejects_untrusted_paths_protects_busy_and_modified_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = rendered(root, "graph TD\n A-->B");
    let svg = file_path(&data["url"]);
    let png = file_path(&data["pngUrl"]);
    let old = set_age(&svg, 3600);
    set_age(&png, 3600);
    let preview = || cache(root, &["preview", "60"], &Value::Null);
    let items = preview()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 2);
    let mut invalid = items.clone();
    invalid[1]["file"] = format!("../{}", svg.file_name().unwrap().to_str().unwrap()).into();
    for (age, input, reason) in [
        ("59", &items, "至少保留最近 60 秒"),
        ("60", &invalid, "无效的清理清单"),
    ] {
        // 无效时长在读取标准输入前就会被拒绝，提前备好清单，避免父进程写入已关闭的管道。
        let mut batch = tempfile::tempfile_in(root).unwrap();
        serde_json::to_writer(&mut batch, input).unwrap();
        batch.rewind().unwrap();
        let result = renderer(root)
            .args(["--cache", "clean", age])
            .stdin(batch)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&result.stderr).contains(reason));
        assert!(svg.is_file() && png.is_file());
    }
    let busy = File::open(&png).unwrap();
    busy.lock_shared().unwrap();
    assert_eq!(preview()["eligible"], 1);
    let mut changed = fs::read(&svg).unwrap();
    changed[40] ^= 1;
    fs::write(&svg, &changed).unwrap();
    File::options()
        .write(true)
        .open(&svg)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let result = cache(root, &["clean", "60"], &items);
    assert_eq!(result["skipped"], 2);
    assert_eq!(result["removed"], 0);
    assert_eq!(result["bytes"], 0);
    assert_eq!(fs::read(&svg).unwrap(), changed);
    drop(busy);
    assert_eq!(cache(root, &["clean", "60"], &items)["removed"], 1);
    assert!(svg.is_file() && !png.exists());
}

#[test]
fn cache_clean_reports_partial_failure_and_a_fresh_preview_can_retry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = rendered(root, "graph TD\n A[中文]-->B");
    let svg = file_path(&data["url"]);
    let png = file_path(&data["pngUrl"]);
    let svg_size = svg.metadata().unwrap().len();
    let png_size = png.metadata().unwrap().len();
    set_age(&svg, 600);
    set_age(&png, 600);
    let preview = || cache(root, &["preview", "60"], &Value::Null);
    let batch = preview();
    assert_eq!(batch["eligible"], 2, "{batch}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&png, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    let denied = {
        use std::os::windows::fs::OpenOptionsExt;
        File::options().read(true).share_mode(0).open(&png).unwrap()
    };
    let result = cache(root, &["clean", "60"], &batch["items"]);
    assert_eq!(result["removed"], 1);
    assert_eq!(result["bytes"], svg_size);
    assert_eq!(result["failures"]["count"], 1);
    assert!(
        result["failures"]["examples"][0]
            .as_str()
            .unwrap()
            .contains(".png")
    );
    assert!(!svg.exists() && png.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&png, fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[cfg(windows)]
    drop(denied);
    let retried = cache(root, &["clean", "60"], &preview()["items"]);
    assert_eq!(retried["removed"], 1);
    assert_eq!(retried["bytes"], png_size);
    assert_eq!(retried["failures"]["count"], 0);
    assert_eq!(output_dir(root).read_dir().unwrap().count(), 0);
}

#[test]
fn cache_previews_and_cleans_at_most_one_batch_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let data = rendered(root, "graph TD\n A-->B");
    let pele = output_dir(root);
    let protected = pele.join("0123456789abcdef0123456789abcdef.svg");
    let rejected = save(
        root,
        protected.to_str().unwrap(),
        &image_request(&data, "svg"),
    );
    assert_eq!(rejected.status.code(), Some(1));
    assert!(!protected.exists());
    for i in 0..260 {
        let bytes = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" class="pele pele-flowchart"><text>{i}</text></svg>"#
        );
        let path = pele.join(cache_name(bytes.as_bytes(), "svg"));
        let mut file = tempfile::NamedTempFile::new_in(&pele).unwrap();
        file.write_all(bytes.as_bytes()).unwrap();
        file.persist(&path).unwrap();
        set_age(&path, 600);
    }
    let preview = cache(root, &["preview", "60"], &Value::Null);
    assert_eq!(preview["eligible"], 260);
    assert_eq!(preview["items"].as_array().unwrap().len(), 256);
    let report = cache(root, &["clean", "60"], &preview["items"]);
    assert_eq!(report["removed"], 256);
    assert_eq!(report["bytes"], preview["plannedBytes"]);
    assert_eq!(cache(root, &["status"], &Value::Null)["eligible"], 4);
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
    let svg = fs::read_to_string(&path).unwrap();
    let bytes = STANDARD.decode(result["png"].as_str().unwrap()).unwrap();
    assert_eq!(fs::read(&png).unwrap(), bytes);
    assert!(path.ends_with(cache_name(svg.as_bytes(), "svg")));
    assert!(png.ends_with(cache_name(&bytes, "png")));
    (result, svg)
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
fn only_standalone_commands_and_builtin_names_are_reserved() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "list",
        "load",
        "remove",
        "source",
        "light",
        "source-custom-2",
        "view",
        "save",
        "history",
        "cache",
        "auto",
    ] {
        let value = serde_json::json!({"name": name, "base": "native", "colors": {}});
        fs::write(dir.path().join("theme.json"), value.to_string()).unwrap();
        let out = invoke_with(
            dir.path(),
            "",
            Stdio::piped(),
            &["--load-theme", "theme.json"],
        );
        if matches!(name, "list" | "load" | "remove" | "source" | "light") {
            assert_eq!(out.status.code(), Some(1), "{name}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("冲突"));
        } else {
            assert!(out.status.success(), "{name}");
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap()["name"],
                name
            );
        }
    }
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
fn renders_chinese_labels_in_seven_families_on_light_and_dark_backgrounds() {
    let examples = [
        ("flowchart TD\n A[订单] --> B[完成]", "flowchart", "订单"),
        (
            "sequenceDiagram\n 用户->>服务: 提交订单",
            "sequence",
            "提交订单",
        ),
        ("pie\n \"查询\" : 3\n \"提交\" : 6", "pie", "查询"),
        ("erDiagram\n USER ||--o{ ORDER : 下单", "er", "下单"),
        ("classDiagram\n class Order[\"订单\"]", "class", "订单"),
        (
            "gantt\n title 项目计划\n dateFormat YYYY-MM-DD\n 写入订单 :a1, 2026-01-02, 2d",
            "gantt",
            "写入订单",
        ),
        (
            "stateDiagram-v2\n [*] --> 待处理\n 待处理 --> 已完成",
            "state",
            "已完成",
        ),
    ];
    for (theme, bg) in [("flexoki-light", "#fffcf0"), ("github", "#0d1117")] {
        for (source, kind, label) in examples {
            let (data, svg) = draw_with(source, &["--theme", theme]);
            assert_eq!(data["type"], kind);
            assert!(svg.contains(label), "{theme} {kind}");
            assert!(svg.contains(&format!(r#"fill="{bg}""#)), "{theme} {kind}");
            assert!(has_color(&pixels(&data), bg), "{theme} {kind}");
            if let Some(warning) = data["warning"].as_str() {
                assert!(warning.contains("字体"), "{theme} {kind} {warning}");
            }
            #[cfg(target_os = "linux")]
            assert!(
                data["warning"].is_null(),
                "{theme} {kind}: {}",
                data["warning"]
            );
        }
    }
}

#[test]
fn preserves_label_text_and_escapes_xml() {
    let (data, svg) = draw("sequenceDiagram\n Alice->>Bob: var(--_fg) & hello");
    assert_eq!(data["type"], "sequence");
    assert!(svg.contains("var(--_fg) &amp; hello"));
}

#[test]
fn saves_the_selected_images_and_original_source_without_redrawing() {
    let dir = tempfile::tempdir().unwrap();
    let source = "flowchart LR\r\n  A[中文 订单] --> B[完成]  \r\n";
    let result = rendered(dir.path(), source);
    let path = dir.path().join("图 文");
    fs::create_dir(&path).unwrap();
    for ext in ["svg", "png"] {
        let request = image_request(&result, ext);
        let name = format!("图 文/订单 原图.{ext}");
        let out = save(dir.path(), &name, &request);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let receipt = serde_json::from_slice::<Value>(&out.stdout).unwrap();
        assert_eq!(receipt["path"], name);
        let original = file_path(&request["url"]);
        assert_eq!(
            fs::read(dir.path().join(&name)).unwrap(),
            fs::read(&original).unwrap()
        );
        let mut wrong_hash = request.clone();
        let mut digest = request["sha256"].as_str().unwrap().to_owned();
        let last = digest.pop().unwrap();
        digest.push(if last == '0' { '1' } else { '0' });
        wrong_hash["sha256"] = digest.into();
        let target = format!("图 文/changed.{ext}");
        let failed = save(dir.path(), &target, &wrong_hash);
        assert_eq!(failed.status.code(), Some(1));
        assert!(!dir.path().join(&target).exists());
        fs::write(&original, b"changed").unwrap();
        let failed = save(dir.path(), &target, &request);
        assert_eq!(failed.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&failed.stderr).contains("内容"));
        fs::remove_file(&original).unwrap();
        let failed = save(dir.path(), &target, &request);
        assert_eq!(failed.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&failed.stderr).contains("失效"));
        assert!(!original.exists() && !dir.path().join(target).exists());
    }
    let mmd = path.join("源码.mmd");
    let request = serde_json::json!({ "source": source });
    let out = save(dir.path(), mmd.to_str().unwrap(), &request);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(mmd).unwrap(), source.as_bytes());
    assert_eq!(path.read_dir().unwrap().count(), 3);
    assert_eq!(output_dir(dir.path()).read_dir().unwrap().count(), 0);
}

#[test]
fn rejects_invalid_exports_foreign_files_and_existing_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let result = rendered(dir.path(), "graph LR\n A-->B");
    let image = image_request(&result, "svg");
    let mut foreign = image.clone();
    let original = file_path(&image["url"]);
    let copy = dir.path().join(original.file_name().unwrap());
    fs::copy(original, &copy).unwrap();
    foreign["url"] = Url::from_file_path(&copy).unwrap().to_string().into();
    let source = serde_json::json!({ "source": "graph TD\nA-->B" });
    let target = dir.path().join("exists.svg");
    fs::write(&target, b"mine").unwrap();
    for (name, request) in [
        ("exists.svg", &image),
        ("other.svg", &foreign),
        ("absent/f.svg", &image),
        ("wrong.png", &image),
        ("wrong.mmd", &image),
        ("wrong.svg", &source),
        ("wrong.md", &source),
    ] {
        let out = save(dir.path(), name, request);
        assert_eq!(out.status.code(), Some(1), "{name}");
        assert!(out.stdout.is_empty() && !out.stderr.is_empty());
    }
    assert_eq!(fs::read(&target).unwrap(), b"mine");
    assert_eq!(dir.path().read_dir().unwrap().count(), 3);
    fs::remove_file(&target).unwrap();
    assert!(save(dir.path(), "exists.svg", &image).status.success());
    assert_eq!(fs::read(target).unwrap(), fs::read(copy).unwrap());
}

#[test]
#[cfg(unix)]
fn refuses_symlink_exports_and_read_only_directories() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let request = serde_json::json!({ "source": "graph LR\n A-->B" });
    let target = dir.path().join("data.mmd");
    let other = dir.path().join("user");
    symlink(&other, &target).unwrap();
    for exists in [false, true] {
        if exists {
            fs::write(&other, b"untouched").unwrap();
        }
        let failed = save(dir.path(), "data.mmd", &request);
        assert_eq!(failed.status.code(), Some(1));
        assert_eq!(fs::read_link(&target).unwrap(), other);
        assert_eq!(other.exists(), exists);
    }
    assert_eq!(fs::read(&other).unwrap(), b"untouched");
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let failed = save(dir.path(), "locked/test.mmd", &request);
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(locked.read_dir().unwrap().count(), 0);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        save(dir.path(), "locked/test.mmd", &request)
            .status
            .success()
    );
}

#[test]
#[cfg(target_os = "linux")]
fn failed_receipt_preserves_the_committed_export() {
    let dir = tempfile::tempdir().unwrap();
    let content = serde_json::json!({ "source": "graph TD\n A-->B" });
    let full = File::create("/dev/full").unwrap();
    let failed = invoke_with(
        dir.path(),
        &content.to_string(),
        full.into(),
        &["--save", "a.mmd"],
    );
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("已保存"));
    let retry = save(
        dir.path(),
        "a.mmd",
        &serde_json::json!({ "source": "other" }),
    );
    assert_eq!(retry.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(dir.path().join("a.mmd")).unwrap(),
        "graph TD\n A-->B"
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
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
        if input.ends_with(" A[") {
            assert!(
                stderr.contains("Parse error on line 2:\n A[\n---^\n"),
                "{stderr}"
            );
        }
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
#[cfg(target_os = "linux")]
fn failed_writer_keeps_files_already_delivered_to_another_process() {
    use std::io::{Read, pipe};
    use std::os::fd::AsRawFd;

    let dir = tempfile::tempdir().unwrap();
    let source = "flowchart LR\n A[用户提交] --> B[处理订单] --> C[结束请求]";
    let (mut reader, writer) = pipe().unwrap();
    // SAFETY: writer 的描述符有效，F_SETPIPE_SZ 只调整这根测试管道。
    let size = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    assert!(size >= 4096);
    let mut first = Command::new(env!("CARGO_BIN_EXE_pele-render"))
        .env("TMPDIR", dir.path())
        .stdin(Stdio::piped())
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    first
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    // 收到 JSON 首字节时，两个文件都已发布，余下输出仍堵在管道里。
    reader.read_exact(&mut [0]).unwrap();
    let second = rendered(dir.path(), source);
    assert!(second["png"].as_str().unwrap().len() > size as usize);
    let svg = file_path(&second["url"]);
    let png = file_path(&second["pngUrl"]);
    let original = fs::read(&svg).unwrap();
    assert!(first.try_wait().unwrap().is_none());
    drop(reader);
    let failed = first.wait_with_output().unwrap();
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(fs::read(svg).unwrap(), original);
    assert_eq!(
        fs::read(png).unwrap(),
        STANDARD.decode(second["png"].as_str().unwrap()).unwrap()
    );
}

#[test]
fn conflicting_png_preserves_bytes_and_rolls_back_only_new_svg() {
    let dir = tempfile::Builder::new().prefix("图 表-").tempdir().unwrap();
    let source = "graph LR\n A-->B";
    let result = rendered(dir.path(), source);
    let svg = file_path(&result["url"]);
    let png = file_path(&result["pngUrl"]);
    let original = fs::read(&svg).unwrap();
    let bytes = fs::read(&png).unwrap();
    let mut tampered = bytes.clone();
    *tampered.last_mut().unwrap() ^= 1;
    fs::write(&png, &tampered).unwrap();
    for exists in [true, false] {
        if !exists {
            fs::remove_file(&svg).unwrap();
        }
        let failed = invoke(dir.path(), source, Stdio::piped());
        assert_eq!(failed.status.code(), Some(1));
        assert!(failed.stdout.is_empty());
        let reason = String::from_utf8_lossy(&failed.stderr);
        assert!(
            reason.contains("内容") && reason.contains(".png"),
            "{reason}"
        );
        assert_eq!(fs::read(&png).unwrap(), tampered);
        assert_eq!(svg.exists(), exists, "{reason}");
        if exists {
            assert_eq!(fs::read(&svg).unwrap(), original);
        }
    }
    fs::remove_file(&png).unwrap();
    fs::create_dir(&png).unwrap();
    let failed = invoke(dir.path(), source, Stdio::piped());
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(output_dir(dir.path()).read_dir().unwrap().count(), 1);
    fs::remove_dir(&png).unwrap();
    let retried = rendered(dir.path(), source);
    assert_eq!(fs::read(file_path(&retried["url"])).unwrap(), original);
    assert_eq!(fs::read(file_path(&retried["pngUrl"])).unwrap(), bytes);
}

#[test]
#[cfg(unix)]
fn rejects_symlink_even_when_it_points_to_matching_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let source = "graph LR\n A-->B";
    let result = rendered(dir.path(), source);
    let svg = file_path(&result["url"]);
    let other = dir.path().join("original");
    fs::rename(&svg, &other).unwrap();
    std::os::unix::fs::symlink(&other, &svg).unwrap();
    let out = invoke(dir.path(), source, Stdio::piped());
    assert_eq!(out.status.code(), Some(1));
    assert!(svg.is_symlink() && other.is_file());
}

#[test]
#[cfg(windows)]
fn busy_windows_file_is_preserved_and_can_be_retried() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempfile::Builder::new()
        .prefix("中文 目录")
        .tempdir()
        .unwrap();
    let source = "graph LR\n A-->B";
    let first = rendered(dir.path(), source);
    let path = file_path(&first["pngUrl"]);
    let busy = File::options()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let failed = invoke(dir.path(), source, Stdio::piped());
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    drop(busy);
    assert_eq!(
        fs::read(&path).unwrap(),
        STANDARD.decode(first["png"].as_str().unwrap()).unwrap()
    );
    assert_eq!(rendered(dir.path(), source)["pngUrl"], first["pngUrl"]);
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
    // 无关文件和内容与文件名不一致的文件不参与额度或清理。
    for name in [
        "old.svg",
        "00000000000000000000000000000000.png",
        ".tmp-partial",
    ] {
        let file = File::create(pele.join(name)).unwrap();
        file.set_modified(old).unwrap();
    }
    let mut paths = Vec::new();
    for i in 0..140 {
        let data = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" class="pele pele-flowchart"><text>{i}</text></svg>"#
        );
        let path = pele.join(cache_name(data.as_bytes(), "svg"));
        let mut file = File::create(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        file.write_all(data.as_bytes()).unwrap();
        paths.push(path);
        // 前 5 个文件较新，未满 60 秒，不能被清理。
        file.set_modified(if i < 5 { recent } else { old }).unwrap();
    }
    let run = || {
        let out = invoke(dir.path(), "graph LR\n A-->B", Stdio::piped());
        assert!(out.status.success());
        assert!(
            out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let (first, second) = (run(), run());
    assert_eq!(first["url"], second["url"]);
    assert_eq!(first["pngUrl"], second["pngUrl"]);
    assert!(file_path(&first["url"]).exists() && file_path(&first["pngUrl"]).exists());
    assert_eq!(pele.read_dir().unwrap().count(), 128 + 3);
    for path in &paths[..5] {
        assert!(path.exists());
    }
    // 同一时间戳的文件按名称打破平局，各进程即使遍历顺序不同也保留同一批文件。
    paths[5..].sort();
    for (i, path) in paths[5..].iter().enumerate() {
        assert_eq!(path.exists(), i >= 14, "{}", path.display());
    }
    for name in [
        "old.svg",
        "00000000000000000000000000000000.png",
        ".tmp-partial",
    ] {
        assert!(pele.join(name).exists());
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
