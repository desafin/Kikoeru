//! Kikoeru core: engine-agnostic traits, configuration and the realtime pipeline.
//!
//! Nothing in this crate knows about a concrete model or audio API. Backends live in
//! `kikoeru-engines` and plug in through [`registry::Registry`], so swapping a model
//! is a config edit and adding an engine is one trait impl plus one `register_*` call.

pub mod audio;
pub mod config;
pub mod event;
pub mod filter;
pub mod lang;
pub mod pipeline;
pub mod registry;
pub mod segmenter;
pub mod sink;
pub mod stt;
pub mod translate;
pub mod vad;
