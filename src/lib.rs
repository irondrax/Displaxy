//! Displaxy – gemeinsamer Code für Windows und Linux.

pub mod config;
pub mod logic;
pub mod slot;

#[cfg(target_os = "linux")]
pub mod linux;
