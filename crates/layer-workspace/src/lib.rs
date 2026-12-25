#![cfg_attr(test, allow(unused_must_use))]
//! Workspace ownership and storage policy shared by native and browser hosts.
//! Hosts provide asynchronous transport, lifecycle events and native controls.
mod manager;
mod presentation;
pub use presentation::*;
pub use layer_ui::{FocusTarget, ManagerAction, ManagerButton, ManagerChoice, ManagerDetails, ManagerLayout, ManagerPage, ManagerPrompt,
    ManagerStatus, PackageKind, SwitcherEdit, WorkspaceInput, WorkspacePin, WorkspaceRow, WorkspaceView};
mod prompts;
pub use prompts::*;
mod history_presentation;
pub use history_presentation::*;
mod model;
#[cfg(test)]
mod phone_tests;
mod package;
mod protocol;
pub use package::*;
mod browser;
mod retention;
mod stored_workspace;
pub mod snapshots;
mod store_rules;
pub use browser::BrowserDatabase;
mod controller;
pub use controller::*;
#[cfg(all(test, feature = "native"))]
mod browser_tests;
#[cfg(all(test, feature = "native"))]
mod controller_tests;
#[cfg(all(test, feature = "native"))]
mod history_tests;
#[cfg(all(test, feature = "native"))]
mod recovery_tests;
#[cfg(all(test, feature = "native"))]
mod test_support;
pub use manager::*;
pub use model::*;
pub use protocol::*;
#[cfg(feature = "native")]
mod sqlite;
#[cfg(feature = "native")]
pub use sqlite::{Clock, SqliteStore};
#[cfg(feature = "native")]
mod worker;
#[cfg(feature = "native")]
pub use worker::{StoreReply, StoreWorker, validate_database_export_destination};
#[cfg(feature = "native")]
pub type HostStore = StoreWorker;
#[cfg(target_arch = "wasm32")]
mod browser_transport;
#[cfg(target_arch = "wasm32")]
pub use browser_transport::{BrowserStore, browser_owner, workspace_database};
#[cfg(target_arch = "wasm32")]
pub type HostStore = BrowserStore;

#[cfg(all(test, feature = "native"))]
mod compat_tests;
#[cfg(all(test, feature = "native"))]
mod upgrade_tests;
#[cfg(all(test, feature = "native"))]
mod brush_library_workspace_tests;
