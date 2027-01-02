//! Code shared by the API, the worker and the mock platform.
//!
//! Keeping it in one place means the worker and the platform can never
//! disagree about the job format or how a signature is computed.

pub mod delivery_log;
pub mod hash;
pub mod job;
pub mod queue;
pub mod signing;
pub mod ssrf;
