// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! Watches directories and writes the file changes to list files.

pub mod change;
pub mod config;
pub mod filter;
pub mod paths;
pub mod record;
pub mod walk;
pub mod writer;

/// Result type used across the crate.
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
