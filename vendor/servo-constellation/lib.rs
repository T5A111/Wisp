/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![deny(unsafe_code)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::panic)]

#[macro_use]
mod tracing;

mod broadcastchannel;
mod browsingcontext;
mod constellation;
mod constellation_webview;
mod embedder;
mod event_loop;
mod logging;
mod pipeline;
#[cfg(feature = "multiprocess")]
mod process_manager;
#[cfg(feature = "multiprocess")]
mod sandboxing;
mod screenshot_readiness_request;
mod serviceworker;
mod session_history;
mod sharedworker;

/// Set before Servo starts to keep every page's storage, cookies and HTTP cache in
/// the private set, which stays in memory.
pub static WISP_PRIVATE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// How to interrupt the script of an event loop in this process. The script crate has it.
pub static WISP_INTERRUPT_SCRIPT: std::sync::OnceLock<fn(servo_base::id::ScriptEventLoopId)> =
    std::sync::OnceLock::new();

pub use crate::constellation::{Constellation, InitialConstellationState};
pub use crate::embedder::ConstellationToEmbedderMsg;
pub use crate::event_loop::EventLoop;
#[cfg(feature = "multiprocess")]
pub use crate::event_loop::NewScriptEventLoopProcessInfo;
pub use crate::logging::{FromEmbedderLogger, FromScriptLogger};
#[cfg(feature = "multiprocess")]
pub use crate::sandboxing::{UnprivilegedContent, content_process_sandbox_profile};
