//! Transport layer for MCP communication.
//!
//! Supports stdio (with auto-detect framing) and HTTP transports.

pub mod chat;
pub mod http;
pub mod stdio;
