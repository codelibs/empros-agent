// Copyright 2026 the CodeLibs Project and the Others.
// SPDX-License-Identifier: Apache-2.0

//! One output row.

use chrono::{DateTime, FixedOffset};

use crate::config::EventType;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub event_type: EventType,
    pub path: String,
    pub url: String,
    pub recursive: bool,
    pub timestamp: DateTime<FixedOffset>,
}
