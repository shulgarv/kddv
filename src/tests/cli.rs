//! Cli-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn only_windows_starts_fullscreen() {
    assert_eq!(startup_viewport(true).fullscreen, Some(true));
    let linux = startup_viewport(false);
    assert_eq!(linux.fullscreen, Some(false));
    assert_eq!(linux.inner_size, Some(egui::vec2(900.0, 720.0)));
}

#[test]
fn startup_graphics_limits_windows_drivers_and_preserves_overrides() {
    use eframe::wgpu::Backends;

    let all = Backends::all();
    assert_eq!(
        startup_graphics(true, all, false, None),
        (Backends::DX12, false)
    );
    assert_eq!(
        startup_graphics(true, Backends::GL, true, None),
        (Backends::GL, false)
    );
    assert_eq!(
        startup_graphics(true, all, false, Some(OsStr::new("1"))),
        (Backends::DX12, true)
    );
    assert_eq!(startup_graphics(false, all, false, None), (all, true));
    assert_eq!(
        startup_graphics(false, all, false, Some(OsStr::new("0"))),
        (all, false)
    );
}

#[test]
fn cli_no_arguments_opens_picker() {
    assert_eq!(
        parse_args(args(&[])),
        CliArgs {
            startup: Startup::Picker,
            trace: false,
            scroll_trace: false
        }
    );
}

#[test]
fn cli_synthetic_flag_returns_gradient_and_rejects_path() {
    assert_eq!(
        parse_args(args(&["--synthetic", "--startup-trace"])),
        CliArgs {
            startup: Startup::Synthetic,
            trace: true,
            scroll_trace: false
        }
    );
    assert_eq!(
        parse_args(args(&["--synthetic", "scan.dcm"])),
        CliArgs {
            startup: Startup::Error("--synthetic не сочетается с путём"),
            trace: false,
            scroll_trace: false
        }
    );
    assert_eq!(
        parse_args(args(&["--", "--synthetic"])),
        CliArgs {
            startup: Startup::File(PathBuf::from("--synthetic")),
            trace: false,
            scroll_trace: false
        }
    );
}

#[test]
fn cli_path_and_trace_flag() {
    assert_eq!(
        parse_args(args(&["--startup-trace", "scan.bin"])),
        CliArgs {
            startup: Startup::File(PathBuf::from("scan.bin")),
            trace: true,
            scroll_trace: false
        }
    );
}

#[test]
fn cli_scroll_trace_is_independent_of_startup_trace() {
    assert_eq!(
        parse_args(args(&["--scroll-trace", "scan.bin"])),
        CliArgs {
            startup: Startup::File(PathBuf::from("scan.bin")),
            trace: false,
            scroll_trace: true
        }
    );
    assert_eq!(
        parse_args(args(&["--startup-trace", "--scroll-trace"])),
        CliArgs {
            startup: Startup::Picker,
            trace: true,
            scroll_trace: true
        }
    );
}

#[test]
fn cli_double_dash_allows_flag_like_path() {
    assert_eq!(
        parse_args(args(&["--", "--startup-trace"])),
        CliArgs {
            startup: Startup::File(PathBuf::from("--startup-trace")),
            trace: false,
            scroll_trace: false
        }
    );
}

#[test]
fn cli_rejects_unknown_flags_and_extra_arguments() {
    assert_eq!(
        parse_args(args(&["--bogus"])),
        CliArgs {
            startup: Startup::Error("Неизвестный флаг"),
            trace: false,
            scroll_trace: false
        }
    );
    assert_eq!(
        parse_args(args(&["first.dcm", "second.dcm"])),
        CliArgs {
            startup: Startup::Error("Лишние аргументы"),
            trace: false,
            scroll_trace: false
        }
    );
    assert_eq!(
        parse_args(args(&["--startup-trace", "first.dcm", "--other"])),
        CliArgs {
            startup: Startup::Error("Неизвестный флаг"),
            trace: true,
            scroll_trace: false
        }
    );
}
