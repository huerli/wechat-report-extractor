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
mod report_config;
mod sheet_check;
mod sheet_sync;
mod sheet_webview;
mod storage;
mod tencent_docs;
mod tencent_mcp;
mod updater;
mod wechatauto;

use std::{env, path::PathBuf, process::ExitCode};

#[cfg(windows)]
fn detach_own_console_if_standalone() {
    use windows_sys::Win32::System::Console::{
        FreeConsole, GetConsoleProcessList, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
        // Only detach if we are the sole process in a newly allocated console (e.g. double-clicked from Explorer).
        if count == 1 && FreeConsole() != 0 {
            // Clear dangling console handles left behind by FreeConsole(); otherwise Rust's
            // std::process::Command::spawn fails with ERROR_INVALID_HANDLE (os error 6) when
            // trying to inherit/duplicate stdin/stdout/stderr for child processes.
            let _ = SetStdHandle(STD_INPUT_HANDLE, std::ptr::null_mut());
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, std::ptr::null_mut());
            let _ = SetStdHandle(STD_ERROR_HANDLE, std::ptr::null_mut());
        }
    }
}

fn main() -> ExitCode {
    // CLI login and background sheet operations also create WebKit windows.
    toolbox_updater::configure_webkit_for_nvidia();
    let args: Vec<String> = env::args().skip(1).collect();

    if args.as_slice() == ["tencent-docs-mcp"] {
        return tencent_mcp::serve();
    }
    if args.as_slice() == ["tencent-docs-login"] {
        #[cfg(windows)]
        detach_own_console_if_standalone();
        return match gui::launch(None, true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        };
    }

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

    match gui::launch(config_path, false) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
