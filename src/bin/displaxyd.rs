//! Displaxy-Hintergrunddienst für Linux.

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(displaxy::linux::daemon::main());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("displaxyd läuft nur unter Linux.");
    std::process::exit(1);
}
