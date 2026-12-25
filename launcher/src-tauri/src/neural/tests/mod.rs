//! The same steps on two copies of an install, one for the functions of `release/jaxe.ps1` (`tools/neural.ps1`) and
//! one for this launcher: `twin.rs` runs them and compares, `cases.rs` has the steps. What only this launcher does, and
//! failures that cannot be provoked in both, are in `faults.rs`.

mod cases;
pub mod ends;
mod faults;
mod twin;
