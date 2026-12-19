//! Intake: the contract edge. It authenticates, validates, has the archive record what it
//! accepted and hands the work to its owner; it keeps nothing (ARCH-CONTRACT-BOUNDARY).

mod auth;
mod dispatcher;
pub mod http;

pub use self::auth::Keys;
pub use self::dispatcher::Dispatcher;
