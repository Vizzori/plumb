//! plumb's own tests of the running service: what FEAT-1's scenarios do not say and a user would
//! still notice, such as a restart, a lost answer or a setting plumb cannot honour. The daemon is
//! the built binary, driven over HTTP, with the same stores and fake edge as the acceptance suite.

#[allow(dead_code)]
#[path = "../acceptance/change.rs"]
mod change;
#[allow(dead_code)]
mod harness;

mod answers;
mod contract;
mod learning;
mod limits;
mod outcomes;
mod restarts;
mod settings;
