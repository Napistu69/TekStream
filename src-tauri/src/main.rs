// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--diagnose" || a == "--version" || a == "-V") {
        // Headless: no window, no tray, no hotkeys. Exit 0 only when all ten checks pass.
        attach_console();
        if args.iter().any(|a| a == "--version" || a == "-V") {
            println!("TekStream {}", tekstream_core::VERSION);
            return;
        }
        let report = tekstream_lib::diagnose();
        let text = report.to_text();
        println!("{text}");
        let out = std::env::temp_dir().join("tekstream-diagnose.txt");
        if std::fs::write(&out, &text).is_ok() {
            println!("(also saved to {})", out.display());
        }
        std::process::exit(if report.ok { 0 } else { 1 });
    }
    tekstream_lib::run()
}

/// A GUI-subsystem exe has no console; borrow the parent's so --diagnose can print.
/// AttachConsole alone is not enough: a GUI exe started from PowerShell has no standard output
/// handle, so println! would still go nowhere. If stdout or stderr are missing, point them at the
/// console. Handles that were redirected (to a file or a pipe) are left alone.
#[cfg(windows)]
fn attach_console() {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let h = GetStdHandle(which);
            if h.is_null() || h as isize == -1 {
                if let Ok(f) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                    SetStdHandle(which, f.into_raw_handle() as _);
                }
            }
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}
