//! Host-side validation, settings, and the activation-scoped result queue.

pub mod results;
pub mod settings;
pub mod validate;

pub use results::{HostResultSink, ResultQueue};
pub use settings::{FileSettings, MemorySettings, validate_setting_key};
pub use validate::{check_view_command, validate_descriptor};
