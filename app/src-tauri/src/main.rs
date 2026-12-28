// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // An approval runs this program again, as the approver and its key helper.
    if let Some(code) = yk_nudge::approve::dispatch() {
        return code;
    }
    app_lib::run();
    ExitCode::SUCCESS
}
