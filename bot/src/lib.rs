//! Rust runtime for Kiku Discord Studio.
//!
//! Ported from the JavaScript host. Modules land here as their JS counterparts
//! are retired; nothing in `src/` or `setup/` is deleted until the matching
//! Rust implementation and tests pass.

pub mod brain;
pub mod api;
pub mod asr;
pub mod autonomy;
pub mod avatar;
pub mod backup;
pub mod brain_client;
pub mod call_memory;
pub mod cascade;
pub mod channel_debug;
pub mod config;
pub mod conversation_api;
pub mod discord;
pub mod drama3_setup;
pub mod embedding;
pub mod env;
pub mod error;
pub mod launcher;
pub mod lab;
pub mod lab_chat;
pub mod lab_server;
pub mod haru;
pub mod live;
pub mod live_model_changes;
pub mod bridge;
pub mod integration_actions;
pub mod identity;
pub mod integrations;
pub mod media;
pub mod members;
pub mod model_catalog;
pub mod model_lifecycle;
pub mod model_manager;
pub mod local_call;
pub mod moderation;
pub mod moderation_rules;
pub mod call_questions;
pub mod persona_editor;
pub mod runtime;
pub mod settings;
pub mod setup_helpers;
pub mod spoken;
pub mod studio;
pub mod text_models;
pub mod tts;
pub mod sov_omni;
pub mod store;
pub mod tools;
pub mod voice_actions;
pub mod voice_preview;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");