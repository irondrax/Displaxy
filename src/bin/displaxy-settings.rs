//! Displaxy-Einstellungsfenster für Linux.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    displaxy::linux::gui::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("displaxy-settings läuft nur unter Linux.");
    std::process::exit(1);
}
