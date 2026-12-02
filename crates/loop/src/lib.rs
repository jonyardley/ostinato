//! The loop, in Rust: start, watch and finish one attempt at an issue, then
//! pick the next. Owned by loop lanes 3a, 3b, 3c, 10 and 11, which fill it
//! in; docs/loop.md is the design.

pub mod finish;
pub mod interrupt;
pub mod limits;
pub mod lines;
pub mod park;
pub mod price;
pub mod ready;
pub mod reap;
pub mod retro;
pub mod session;
pub mod spend;
pub mod start;
pub mod trust;
pub mod verdict;
pub mod watch;
