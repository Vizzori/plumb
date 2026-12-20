//! plumb's review service: one daemon made of seven bounded contexts.
//!
//! Each context is a module that is entered only through its port and left only through its own
//! client for each dependency (FEAT-1, ARCH-PORTS-ONLY). What FEAT-1 asks for and this code does
//! not do yet is listed in the README, under "Known gaps".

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
