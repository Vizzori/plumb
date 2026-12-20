//! Building blocks every context uses and none owns: a store connection for a context's own
//! role, secret references, source text handling and a seeded random source.

pub mod change_text;
pub mod diff;
pub mod rng;
pub mod secret;
pub mod step_call;
pub mod store;
pub mod syntax;
pub mod text;
pub mod window;
