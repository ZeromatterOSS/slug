//! Bounded inputs and captures. Only Loading and Core grant observation provenance.
//! These builders perform no I/O and do not mint a native source capability.

mod budget;
mod builder;
mod result;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use budget::PayloadReservation;
pub use budget::SelectedScratchPayloadBudget;
pub use budget::SelectedScratchResources;
pub use builder::SelectedScratchPrefixBuilder;
pub use result::*;
pub use types::*;
