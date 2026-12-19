//! plumb's review service: one daemon made of seven bounded contexts.
//!
//! Each context is a module that is entered only through its port and left only through its own
//! client for each dependency (FEAT-1, ARCH-PORTS-ONLY). This revision is the stub that the
//! black-box suite runs against before the implementation is written: every port and every
//! operation of the HTTP contract answers "not implemented".

pub mod archive;
pub mod config;
pub mod contract;
pub mod daemon;
pub mod gateway;
pub mod intake;
pub mod outcomes;
pub mod port;
pub mod project;
pub mod review;
pub mod rules;
pub mod shared;
pub mod tuning;
