//! Build script: turns opaque Xtensa linker failures into actionable hints.
//!
//! The linker flags themselves (`-nostartfiles`, `-Tlinkall.x`) live in
//! `.cargo/config.toml`. This script registers itself as the GNU linker's
//! `--error-handling-script`: on an undefined symbol, the linker runs it again
//! with the error kind and symbol name, and it prints the usual cause.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    if let (Some(kind), Some(symbol)) = (args.next(), args.next()) {
        return explain_link_error(&kind, &symbol);
    }

    println!("cargo:rerun-if-changed=build.rs");
    match std::env::current_exe() {
        Ok(script) => println!(
            "cargo:rustc-link-arg=-Wl,--error-handling-script={}",
            script.display()
        ),
        Err(error) => println!("cargo:warning=linker hints disabled: {error}"),
    }
    ExitCode::SUCCESS
}

fn explain_link_error(kind: &str, symbol: &str) -> ExitCode {
    if kind != "undefined-symbol" {
        return ExitCode::FAILURE;
    }
    let hint = match symbol {
        "_stack_start" => Some("is the `linkall.x` linker script missing from the rustflags?"),
        "esp_app_desc" => Some("add `esp_bootloader_esp_idf::esp_app_desc!();` to main.rs"),
        symbol if symbol.starts_with("_embassy_time_") => {
            Some("no Embassy time driver: start esp-rtos with its `embassy` feature enabled")
        }
        symbol if symbol.starts_with("esp_rtos_") => {
            Some("esp-rtos is not started: call `esp_rtos::start(..)` before using it")
        }
        "malloc" | "free" | "calloc" | "realloc" => {
            Some("heap symbols requested, but this firmware is allocation-free by design")
        }
        _ => None,
    };
    if let Some(hint) = hint {
        eprintln!("\nhint: `{symbol}` is undefined: {hint}\n");
    }
    ExitCode::SUCCESS
}
