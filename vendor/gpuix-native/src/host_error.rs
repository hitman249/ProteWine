//! Ошибки хоста GPUI: замена napi::Error.

use std::fmt;

#[derive(Debug, Clone)]
pub struct HostError {
    message: String,
}

impl HostError {
    pub fn from_reason(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HostError {}

impl From<anyhow::Error> for HostError {
    fn from(error: anyhow::Error) -> Self {
        Self::from_reason(format!("{error:#}"))
    }
}

impl From<std::io::Error> for HostError {
    fn from(error: std::io::Error) -> Self {
        Self::from_reason(error.to_string())
    }
}

impl From<serde_json::Error> for HostError {
    fn from(error: serde_json::Error) -> Self {
        Self::from_reason(error.to_string())
    }
}

pub type HostResult<T> = std::result::Result<T, HostError>;
