mod antigravity;
mod cli;
mod clipboard_watch;
mod collector;
mod extractor;
mod gui;
mod image_slice;
mod models;
mod platform_client;
mod qqdocs;
mod sheet_webview;
mod storage;
mod tencent_docs;
mod updater;
mod wechatauto;

use std::{env, path::PathBuf, process::ExitCode};

#[cfg(windows)]
fn detach_own_console_if_standalone() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
        // Only detach if we are the sole process in a newly allocated console (e.g. double-clicked from Explorer).
        if count == 1 {
            FreeConsole();
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.is_empty() {
        return run_gui(None);
    }

    if args[0] == "gui" {
        let config_path = match args.as_slice() {
            [_] => None,
            [_, flag, val] if flag == "--config" && !val.trim().is_empty() => {
                Some(PathBuf::from(val))
            }
            _ => {
                eprintln!("用法：wechat-report-extractor gui [--config <collector.json>]");
                return ExitCode::from(2);
            }
        };
        return run_gui(config_path);
    }

    cli::run_cli(&args)
}

fn run_gui(config_path: Option<PathBuf>) -> ExitCode {
    #[cfg(windows)]
    detach_own_console_if_standalone();

    match gui::launch(config_path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
