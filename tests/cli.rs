use std::fs::{self, File};
use std::path::Path;
use std::process::{Command, Output};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use url::Url;

fn program(dir: &Path) -> Command {
    let mut exe = Command::new(env!("CARGO_BIN_EXE_pele-render"));
    exe.current_dir(dir)
        .env("TMPDIR", dir)
        .env("TMP", dir)
        .env("TEMP", dir)
        .env("PATH", "");
    exe
}

fn run(dir: &Path, args: &[&str], status: i32) -> Output {
    let out = program(dir).args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(status), "{args:?} {out:?}");
    if status != 0 {
        assert!(!out.stderr.is_empty() && out.stdout.is_empty());
    }
    out
}

#[test]
fn renders_exact_plugin_bytes_without_temp_images_or_overwriting_files() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let source = "系统 架构.mmd";
    fs::write(
        cwd.join(source),
        "flowchart LR\n  A[中文] --> B[处理订单]\n",
    )
    .unwrap();
    let svg = ["render", source, "-o", "原 图.svg", "--theme", "github"];
    let png = ["render", source, "--theme", "github", "-o", "预览.png"];
    run(cwd, &svg, 0);
    run(cwd, &png, 0);
    assert_eq!(fs::read_dir(cwd).unwrap().count(), 3);
    let actual_svg = fs::read(cwd.join("原 图.svg")).unwrap();
    let actual_png = fs::read(cwd.join("预览.png")).unwrap();
    let plugin = program(cwd)
        .args(["--theme", "github"])
        .stdin(File::open(cwd.join(source)).unwrap())
        .output()
        .unwrap();
    assert!(plugin.status.success(), "{plugin:?}");
    let data: Value = serde_json::from_slice(&plugin.stdout).unwrap();
    let url = Url::parse(data["url"].as_str().unwrap()).unwrap();
    assert_eq!(actual_svg, fs::read(url.to_file_path().unwrap()).unwrap());
    assert_eq!(
        actual_png,
        STANDARD.decode(data["png"].as_str().unwrap()).unwrap()
    );
    fs::write(cwd.join(source), "graph TD\n A-->C-->B").unwrap();
    run(cwd, &svg, 1);
    run(cwd, &png, 1);
    assert_eq!(actual_svg, fs::read(cwd.join("原 图.svg")).unwrap());
    assert_eq!(actual_png, fs::read(cwd.join("预览.png")).unwrap());
    assert_eq!(fs::read_dir(cwd).unwrap().count(), 4);
}

#[test]
fn check_exit_codes_and_errors_leave_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let input = cwd.join("case.mmd");
    let check = ["check", "case.mmd"];
    run(cwd, &check, 1);
    run(cwd, &["check", "."], 1);
    fs::write(&input, "flowchart TD\n A-->B").unwrap();
    run(cwd, &check, 0);
    for args in [
        &["render", "case.mmd"][..],
        &["render", "case.mmd", "-o", "bad.mmd"],
        &["render", "case.mmd", "-o", "ok.svg", "--theme", "missing"],
        &["render", "case.mmd", "-o", "a.svg", "-o", "b.svg"],
        &["render", "case.mmd", "-o", "missing/output.png"],
        &["check", "case.mmd", "-o", "bad.svg"],
        &["themes", "bad"],
    ] {
        run(cwd, args, 1);
    }
    fs::write(&input, "flowchart TD\n A[").unwrap();
    let error = run(cwd, &check, 2);
    let message = String::from_utf8(error.stderr).unwrap();
    assert!(
        message.contains("line 2") && message.contains("---^"),
        "{message}"
    );
    run(cwd, &["render", "case.mmd", "-o", "out.svg"], 2);
    fs::write(&input, "中".repeat(20_001)).unwrap();
    let too_large = run(cwd, &check, 2);
    assert!(String::from_utf8_lossy(&too_large.stderr).contains("20000"));
    fs::write(&input, [0xff, 0xff]).unwrap();
    run(cwd, &check, 1);
    assert_eq!(fs::read_dir(cwd).unwrap().count(), 1);
}

#[test]
fn lists_all_presets_and_renders_the_light_alias_with_no_extra_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let out = run(cwd, &["themes"], 0);
    let themes = String::from_utf8(out.stdout).unwrap();
    let presets: Value = serde_json::from_str(include_str!("../palettes/builtins.json")).unwrap();
    let mut lines = themes.lines();
    for name in presets.as_object().unwrap().keys() {
        assert_eq!(lines.next(), Some(name.as_str()));
    }
    assert_eq!(lines.next(), Some("light -> native"));
    assert_eq!(lines.next(), None);
    let help = run(cwd, &["--cli"], 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains("pele render"));
    let version = run(cwd, &["--version"], 0);
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("pele ", env!("CARGO_PKG_VERSION"))
    );
    fs::write(cwd.join("in.mmd"), "graph TD\n A-->B").unwrap();
    run(cwd, &["render", "in.mmd", "-o", "default.svg"], 0);
    run(
        cwd,
        &[
            "--cli",
            "render",
            "in.mmd",
            "-o",
            "alias.SVG",
            "--theme",
            "light",
        ],
        0,
    );
    assert_eq!(
        fs::read(cwd.join("default.svg")).unwrap(),
        fs::read(cwd.join("alias.SVG")).unwrap()
    );
}
