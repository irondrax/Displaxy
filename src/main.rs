//! Displaxy – schlanker Helligkeitsregler für mehrere Monitore (Windows).
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
use displaxy::{config, logic, slot};
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    win::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "Dieses Programm ist die Windows-Version. Unter Linux: displaxyd und displaxy-settings."
    );
    std::process::exit(1);
}
