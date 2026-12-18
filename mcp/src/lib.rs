//! Kyber's MCP gateway tooling.
//!
//! - [`matrix`]: the tool matrix (`tools.toml`), parsed into checked types.
//! - [`render`]: gateway setup and Hermes snippets from the matrix.
//! - [`envfile`]: merging keys into a bot's `.env` without touching other lines.
//! - [`papers`]: the papers MCP server and its stores (local files, SurfSense).

pub mod envfile;
pub mod matrix;
pub mod papers;
pub mod render;
