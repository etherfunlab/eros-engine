// SPDX-License-Identifier: AGPL-3.0-only
//! HTTP clients for external LLM + embedding providers, and the TOML task→model config.

pub mod byok;
pub mod byte_bpe;
pub mod embedding;
pub mod error;
pub mod failure;
pub mod model_config;
pub mod openrouter;
pub mod provider;
pub mod stream_clean;
pub mod stream_scrub;
pub mod venice_billing;
pub mod voyage;

pub use error::LlmError;
