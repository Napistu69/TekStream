//! TekStream engine. Everything the Studio window and the `tekstream-cli` tool share.
//!
//! The design in one paragraph: one FFmpeg process (the *encoder*) captures the chosen screen or
//! window, draws the picture-in-picture overlay, takes the mixed sound that TekStream's own audio
//! mixer pipes into it, encodes once with the best encoder this PC has, and writes FLV packets to
//! TekStream. TekStream then fans those packets out to independent *sinks*: the recorder (its own
//! FFmpeg writing crash-safe MKV or fragmented MP4), the livestream relay (its own FFmpeg pushing
//! RTMP/RTMPS, restarted with backoff if the network drops, without touching the recording), and
//! the in-memory replay buffer. FFmpeg is always a separate program, never linked.

pub mod audio;
pub mod credentials;
pub mod diagnose;
pub mod encoders;
pub mod ffmpeg;
pub mod flv;
pub mod linked_names;
pub mod pipeline;
pub mod preflight;
pub mod proc_tree;
pub mod progress;
pub mod replay;
pub mod scene;
pub mod settings;
pub mod sources;
pub mod stream;
pub mod studio;
pub mod util;

pub use serde;
pub use serde_json;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_NAME: &str = "TekStream";
pub const GITHUB: &str = "https://github.com/Napistu69/TekStream";
pub const RELEASES: &str = "https://github.com/Napistu69/TekStream/releases";
pub const OVERSEER: &str = "https://overseer.ae";
pub const FFMPEG_DOWNLOAD: &str = "https://ffmpeg.org/download.html";

pub type Result<T> = std::result::Result<T, String>;
