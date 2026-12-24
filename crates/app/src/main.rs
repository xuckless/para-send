//! Para Send's desktop app: a tray icon with a popover, over the same engine as the command line.
// No console window beside the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod device;
mod devices;
#[cfg(test)]
mod flows;
mod history;
mod hub;
mod popover;
mod shell;
mod theme;
mod window;

fn main() -> Result<(), parallax::Error> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    parallax::run(shell::launch)
}
