//! HTTP service for durable Engine runs. The shared engine crate remains
//! independent from HTTP and can still be used directly by Rust consumers.

#![recursion_limit = "256"]

mod service;

pub use service::{ServerConfig, ServerError, ServicesConfig, build_router, recover_startup};
