// SPDX-License-Identifier: GPL-3.0-only

//! Library surface for the Launch Control daemon.
//!
//! The binary is a thin wrapper around these modules; tests use the library
//! directly with fake device backends.

pub mod dbus;
pub mod device;
pub mod watcher;
