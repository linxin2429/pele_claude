use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

const MANIFEST: &str = ".claude-plugin/plugin.json";
pub const RECEIPT: &str = ".pele-install.json";
const BASE: &[&str] = &[
    MANIFEST,
    "README.md",
    "docs/ghostty-herdr.png",
    "docs/previews/light.png",
    "docs/previews/themes.html",
    "docs/previews/themes.png",
    "hooks/hooks.json",
    "hooks/register.js",
    "palettes/builtins.json",
    "palettes/gruvbox-LICENSE",
    "palettes/ocean.json",
    "vendor/pele/LICENSE",
];
const WRAPPER: &[&str] = &["LICENSE", "bin/pele-render"];
const CURRENT: &[&str] = &[
    "bin/pele",
    "hooks/cache.js",
    "hooks/diagrams.js",
    "hooks/state.d.ts",
];

#[derive(Deserialize)]
struct Manifest {
    name: String,
    version: String,
}

#[derive(Deserialize, Serialize)]
pub struct Backup {
    pub directory: String,
    pub digest: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: String,
    managed: BTreeMap<PathBuf, (u32, String)>,
    previous: Option<Backup>,
}

pub struct Plugin {
    pub version: String,
    pub tree: Tree,
    pub previous: Option<Backup>,
    managed: BTreeSet<PathBuf>,
}

// 除内容外还要核对目录和文件的实际身份。交换目录会改变 ctime，不能用它判断交换结果。
#[derive(Serialize, PartialEq, Eq)]
struct Entry {
    id: (u64, u64),
    mode: u32,
    hash: Option<String>,
}

#[derive(Serialize, PartialEq, Eq)]
pub struct Tree(BTreeMap<PathBuf, Entry>);

fn regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "{} 必须是普通文件",
        path.display()
    );
    Ok(file)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let file = regular(path).with_context(|| format!("无法读取 {}", path.display()))?;
    let mut data = Vec::new();
    file.take(128 * 1024 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= 128 * 1024, "{} 过大", path.display());
    serde_json::from_slice(&data).with_context(|| format!("清单无效 {}", path.display()))
}

fn manifest(root: &Path) -> Result<Manifest> {
    directory_id(root)?;
    directory_id(&root.join(".claude-plugin"))?;
    let data: Manifest = read_json(&root.join(MANIFEST))?;
    ensure!(data.name == "pele-mermaid", "目标不属于 pele-mermaid");
    version(&data.version)?;
    Ok(data)
}

pub fn version(text: &str) -> Result<[u32; 3]> {
    let mut parts = text.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next().context("缺少版本号段")?;
        *n = part.parse().context("版本号须为三段数字")?;
        ensure!(n.to_string() == part, "版本号格式错误");
    }
    ensure!(parts.next().is_none(), "版本号格式错误");
    Ok(numbers)
}

pub fn directory_id(path: &Path) -> Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_dir(), "{} 必须是实际目录", path.display());
    Ok((meta.dev(), meta.ino()))
}

impl Tree {
    pub fn scan(root: &Path) -> Result<Self> {
        let root_id = directory_id(root)?;
        let mut entries = BTreeMap::new();
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            let path = if relative.as_os_str().is_empty() {
                root.to_owned()
            } else {
                root.join(&relative)
            };
            let meta = fs::symlink_metadata(&path)?;
            // SAFETY: geteuid 没有前置条件。
            ensure!(
                meta.uid() == unsafe { libc::geteuid() },
                "非当前用户所有 {}",
                path.display()
            );
            let hash = if meta.is_dir() {
                for item in fs::read_dir(&path)? {
                    pending.push(relative.join(item?.file_name()));
                }
                None
            } else {
                ensure!(
                    meta.is_file() && meta.nlink() == 1,
                    "请先移出链接或特殊文件 {}",
                    path.display()
                );
                let mut file = regular(&path)?;
                let opened = file.metadata()?;
                ensure!(
                    (meta.dev(), meta.ino()) == (opened.dev(), opened.ino()),
                    "读取时文件已被替换 {}",
                    path.display()
                );
                let mut hash = Sha256::new();
                io::copy(&mut file, &mut hash)?;
                Some(format!("{:x}", hash.finalize()))
            };
            entries.insert(
                relative,
                Entry {
                    id: (meta.dev(), meta.ino()),
                    mode: meta.mode(),
                    hash,
                },
            );
        }
        let tree = Self(entries);
        ensure!(
            tree.id() == root_id && directory_id(root)? == root_id,
            "读取时目录已被替换 {}",
            root.display()
        );
        Ok(tree)
    }

    pub fn check(&self, root: &Path) -> Result<()> {
        ensure!(
            self == &Self::scan(root)?,
            "核对后目标发生变化 {}",
            root.display()
        );
        Ok(())
    }

    pub fn id(&self) -> (u64, u64) {
        self.0[Path::new("")].id
    }

    pub fn digest(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }

    fn file(&self, path: &Path) -> Result<(u32, String)> {
        let entry = self
            .0
            .get(path)
            .filter(|item| item.hash.is_some())
            .with_context(|| format!("缺少插件文件 {}", path.display()))?;
        Ok((entry.mode, entry.hash.clone().unwrap()))
    }
}

fn native() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("bin/pele-render-Linux-x86_64"),
        ("linux", "aarch64") => Ok("bin/pele-render-Linux-aarch64"),
        ("macos", "aarch64") => Ok("bin/pele-render-Darwin-arm64"),
        _ => bail!("不支持当前平台的源码安装"),
    }
}

// 旧版未记录文件清单。按路径排序后对随源码安装的 sha256sum 输出再取 SHA-256。
// 平台二进制随编译器和系统不同，按本次读取的摘要备份并在回滚前复核。
fn legacy(tree: &Tree, name: &str) -> Result<BTreeSet<PathBuf>> {
    let expected: &[&str] = match name {
        "0.3.1" => &["250fc60450b15b051d63573ab08c1f4b8729ecbf27d27d3668497786ae298421"],
        "0.4.0" => &["81848b5ad9d79b91f24195fce8cd7370003776f1fda37f1cf214e881a81544b7"],
        "0.5.0" => &["faf1bacf9f38964fa1aa43a9f3d892376546a46f9c3a09021f90bb6c9961b7f3"],
        "0.6.0" => &[
            "62e560f5311a8fca18040850ae1043b2ae9e857a0202aaff23c61172c657959a",
            "83105684c29a57860b4af8973ab9a7ec5aa4640190351c69395a45b77d543ded",
            "4290f94e14c69391f9dc7578e545b653cf724fd9729eca8a329c79edb314f1f7",
        ],
        _ => bail!("无法确认 {name} 的源码安装归属，未更改原目录"),
    };
    let mut paths: BTreeSet<PathBuf> = BASE.iter().map(PathBuf::from).collect();
    let wrapped = matches!(name, "0.5.0" | "0.6.0");
    if wrapped {
        paths.extend(WRAPPER.iter().map(PathBuf::from));
    }
    let mut hash = Sha256::new();
    for path in &paths {
        writeln!(hash, "{}  {}", tree.file(path)?.1, path.display())?;
    }
    let digest = format!("{:x}", hash.finalize());
    ensure!(
        expected.contains(&digest.as_str()),
        "旧版自带文件已修改或归属不明，未覆盖原目录"
    );
    let bin = Path::new(if wrapped {
        native()?
    } else {
        "bin/pele-render"
    });
    ensure!(tree.file(bin)?.0 & 0o111 != 0, "旧版渲染器不可执行");
    paths.insert(bin.into());
    Ok(paths)
}

pub fn record(root: &Path, previous: Option<Backup>) -> Result<()> {
    let info = manifest(root)?;
    ensure!(
        info.version == env!("CARGO_PKG_VERSION"),
        "暂存插件与构建版本不一致"
    );
    let hooks: serde_json::Value = read_json(&root.join("hooks/hooks.json"))?;
    ensure!(
        hooks["modules"] == serde_json::json!(["./register.js"]),
        "钩子入口无效"
    );
    let tree = Tree::scan(root)?;
    let mut managed = BTreeMap::new();
    for name in BASE
        .iter()
        .chain(WRAPPER)
        .chain(CURRENT)
        .copied()
        .chain([native()?])
    {
        let path = Path::new(name);
        managed.insert(path.to_owned(), tree.file(path)?);
    }
    ensure!(
        managed.len() == tree.0.values().filter(|item| item.hash.is_some()).count(),
        "暂存目录有未知文件"
    );
    let receipt = Receipt {
        version: info.version,
        managed,
        previous,
    };
    let file = File::create_new(root.join(RECEIPT))?;
    serde_json::to_writer(&file, &receipt)?;
    file.sync_all()?;
    Ok(())
}

impl Plugin {
    pub fn open(root: &Path) -> Result<Self> {
        let Manifest { version, .. } = manifest(root)?;
        let tree = Tree::scan(root)?;
        let (managed, previous) = if tree.0.contains_key(Path::new(RECEIPT)) {
            let receipt: Receipt = read_json(&root.join(RECEIPT))?;
            ensure!(receipt.version == version, "安装记录与插件版本不一致");
            ensure!(
                !receipt.managed.contains_key(Path::new(RECEIPT)),
                "安装记录不能包含自身"
            );
            for (path, value) in &receipt.managed {
                ensure!(
                    &tree.file(path)? == value,
                    "插件自带文件已修改，未覆盖 {}",
                    path.display()
                );
            }
            for path in [MANIFEST, "hooks/register.js", "bin/pele-render", native()?] {
                ensure!(
                    receipt.managed.contains_key(Path::new(path)),
                    "安装记录缺少 {path}"
                );
            }
            let mut paths: BTreeSet<_> = receipt.managed.into_keys().collect();
            paths.insert(RECEIPT.into());
            (paths, receipt.previous)
        } else {
            (legacy(&tree, &version)?, None)
        };
        Ok(Self {
            version,
            tree,
            previous,
            managed,
        })
    }

    // 升级和回滚均保留活动目录中的用户文件。恢复旧版时只取备份里的插件自带文件。
    pub fn copy_into(&self, from: &Path, to: &Path, managed: bool) -> Result<()> {
        let mut permissions = Vec::new();
        for (path, entry) in &self.tree.0 {
            if path.as_os_str().is_empty() {
                continue;
            }
            let target = to.join(path);
            if entry.hash.is_none() {
                if managed && !self.managed.iter().any(|file| file.starts_with(path)) {
                    continue;
                }
                if !target.try_exists()? {
                    fs::create_dir(&target)?;
                    permissions.push((target, fs::Permissions::from_mode(entry.mode & 0o777)));
                } else {
                    directory_id(&target)?;
                }
            } else if self.managed.contains(path) == managed {
                let mut input = regular(&from.join(path))?;
                let mut output = File::create_new(&target)
                    .with_context(|| format!("无法保留 {}，不会覆盖同名文件", path.display()))?;
                io::copy(&mut input, &mut output)?;
                output.set_permissions(fs::Permissions::from_mode(entry.mode & 0o777))?;
                output.sync_all()?;
            }
        }
        for (path, mode) in permissions.into_iter().rev() {
            fs::set_permissions(path, mode)?;
        }
        Ok(())
    }

    pub fn check_extras(&self, destination: &Tree) -> Result<()> {
        for (path, entry) in &self.tree.0 {
            if entry.hash.is_some() && !self.managed.contains(path) {
                ensure!(
                    self.tree.file(path)? == destination.file(path)?,
                    "复制后用户文件有变化 {}",
                    path.display()
                );
            }
        }
        Ok(())
    }
}
