//! Displaxy – schlanker Helligkeitsregler für mehrere Monitore.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod config;
mod logic;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    win::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Displaxy läuft nur unter Windows.");
    std::process::exit(1);
}
