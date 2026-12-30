#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod volume;
#[cfg(windows)]
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = if args == ["--install"] {
        setup::install()
    } else if args == ["--remove"] {
        setup::remove()
    } else if args == ["--service"] {
        service::run()
    } else {
        return;
    };
    if let Err(e) = result {
        setup::show(&format!("索引服务操作失败，{e}"));
        std::process::exit(1)
    }
}
#[cfg(not(windows))]
fn main() {}
