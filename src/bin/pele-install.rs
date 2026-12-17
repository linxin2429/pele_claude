#[cfg(unix)]
#[path = "../installer/mod.rs"]
mod installer;

fn main() -> anyhow::Result<()> {
    #[cfg(unix)]
    return installer::run();
    #[cfg(not(unix))]
    anyhow::bail!("源码安装仅支持 Linux 和 macOS")
}
