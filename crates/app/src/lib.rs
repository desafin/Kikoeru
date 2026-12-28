//! The Kikoeru application: a session runner shared by the graphical overlay
//! and the terminal front end.

pub mod cli;
#[cfg(windows)]
pub mod console;
pub mod gui;
pub mod remote;
pub mod session;
pub mod subtitles;
