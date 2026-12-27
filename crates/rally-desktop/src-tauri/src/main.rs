#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The native voice helper (spawned by dictation as this same binary with
    // `--rally-voice-worker ...`) runs before everything else: no window,
    // config, logging or server setup. Collecting the args is the only work
    // done before it decides. Same dispatch as `crates/rally/src/main.rs`.
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = rally_voice::native::maybe_run_worker(&argv) {
        std::process::exit(code);
    }
    // Before GTK/WebKit init: hide COLRv1 emoji fonts from the bundled
    // renderer, which aborts on them. No-op off Linux / when the user
    // already configured fontconfig.
    rally_desktop::install_fontconfig_colrv1_guard();
    rally_desktop::run();
}
