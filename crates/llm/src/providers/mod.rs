#![doc = include_str!("../docs/providers.md")]

pub(crate) mod anthropic;
#[cfg(feature = "bedrock")]
pub mod bedrock;
#[cfg(test)]
mod fixture_tests;
pub mod generic;
pub(crate) mod http;
pub mod local;
#[cfg(any(feature = "codex", feature = "grok"))]
pub mod oauth;
pub(crate) mod openai;
pub(crate) mod response_stream;
#[cfg(test)]
pub(crate) mod test_capture_server;
pub(crate) mod turns;
#[cfg(feature = "vertex")]
pub(crate) mod vertex;
