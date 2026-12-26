//! Task Manager X: a lightweight native Windows system monitor.
//!
//! * `system` talks to Windows and NVML, one module per subsystem.
//! * `monitoring` runs those collectors on a background thread and publishes snapshots.
//! * `ui` draws the latest snapshot; it never calls a slow system API itself.
//! * `host` owns the window, the tray icon and the software renderer.

#![cfg(windows)]
#![allow(non_upper_case_globals)] // Windows constant names used in patterns

pub mod app;
pub mod host;
pub mod monitoring;
pub mod settings;
pub mod system;
pub mod theme;
pub mod ui;
