//! Whole-chain relationship evaluation, planning, verified staging and durable file transactions.
mod actions;
pub(crate) mod application_progress;
pub(crate) mod bundled_display;
pub(crate) mod candidates;
pub(crate) mod diy_repair;
pub(crate) mod downloaded_source;
mod drop_overwrite;
pub(crate) mod evaluate;
pub(crate) mod evidence;
pub(crate) mod execution;
mod file_changes;
mod file_relations;
mod freshness;
pub(crate) mod guard;
pub(crate) mod install_notes;
pub(crate) mod inventory;
pub(crate) mod inventory_maps;
pub(crate) mod level_trees;
mod live_game;
pub(crate) mod map_file_conflicts;
pub(crate) mod map_payload;
pub(crate) mod model;
pub(crate) mod mutations;
pub(crate) mod payload;
pub(crate) mod planning;
pub(crate) mod preparation;
pub(crate) mod progress;
mod recovery_scope;
pub(crate) mod session;
pub(crate) mod solve;
pub(crate) mod transaction;

pub(crate) use evaluate::evaluate;
#[cfg(test)]
pub(crate) use solve::solve;
#[cfg(test)]
pub(crate) use solve::solve_with_inventory;

#[cfg(test)]
mod orchestration_tests;
#[cfg(test)]
mod tests;
