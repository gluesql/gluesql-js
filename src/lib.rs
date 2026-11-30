pub mod dump;
pub mod team;

#[cfg(any(target_arch = "wasm32", feature = "nodejs"))]
mod payload;

#[cfg(all(not(target_arch = "wasm32"), feature = "nodejs"))]
mod node;

#[cfg(target_arch = "wasm32")]
mod utils;

#[cfg(all(target_arch = "wasm32", not(feature = "opfs")))]
mod wasm;

#[cfg(all(target_arch = "wasm32", feature = "opfs"))]
mod opfs;

#[cfg(all(not(target_arch = "wasm32"), feature = "nodejs"))]
pub use node::Glue;

#[cfg(all(target_arch = "wasm32", not(feature = "opfs")))]
pub use wasm::Glue;

#[cfg(all(target_arch = "wasm32", feature = "opfs"))]
pub use opfs::{Glue, load};
