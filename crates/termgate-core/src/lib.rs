//! UI-independent domain types for TermGate.

pub mod model;
pub mod monitor;
pub mod runtime;
pub mod secret;
pub mod sftp;
pub mod ssh;
pub mod store;
pub mod tunnel;
pub mod update;

pub use model::*;
