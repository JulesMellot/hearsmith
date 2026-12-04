//! Windows plumbing: event subscriptions, HTTP, locale.
//!
//! Every watcher here is event-driven: Windows calls us back, we never poll.
//! Callbacks run on Windows-owned threads and must only post a message to
//! the UI thread.

use std::sync::Arc;

pub mod audio;
pub mod bluetooth;
pub mod devnotify;
pub mod http;
pub mod locale;

/// Thread-safe "something changed" callback.
pub type Callback = Arc<dyn Fn() + Send + Sync>;
