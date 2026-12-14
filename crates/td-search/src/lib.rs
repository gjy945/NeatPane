//! Search and quick-navigation services for NeatPane.
//!
//! * [`scan_start_menu`] discovers launchable applications.
//! * [`SearchIndex`] ranks desktop items and applications.
//! * [`EverythingCli`] optionally adds Everything file-name results through
//!   its command-line client.

#![deny(unsafe_op_in_unsafe_fn)]

mod apps;
mod everything;
mod index;

pub use apps::{scan_start_menu, start_menu_roots, AppEntry};
pub use everything::{parse_output, EverythingCli, EverythingError};
pub use index::{SearchEntry, SearchHit, SearchIndex, SearchKind};
