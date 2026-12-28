//! Recoverable removal: staged files, journals and active manifests form one transaction.

mod delete;
mod directories;
mod errors;
mod file_io;
mod manifests;
mod paths;
mod payload;
mod records;
#[cfg(test)]
mod repository;
mod restore;
mod restore_maps;
mod selection;
mod staging;
pub(crate) mod watch;

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use delete::purge_entry;
pub(crate) use delete::{
    delete, delete_all, purge_mod_dll, purge_package, purge_selected_mod, purge_unmanaged,
};
#[cfg(test)]
pub(crate) use directories::recycle_directories;
pub(crate) use directories::{stage_directory_snapshot, stage_file_snapshot};
#[cfg(test)]
pub(crate) use payload::verified_payload_records;
pub(crate) use records::list;
#[cfg(test)]
pub(crate) use repository::recycle_repository_packages_before_install;
pub(crate) use restore::preflight_restore;
pub(crate) use restore::restore;
pub(crate) use selection::{
    recycle_mod_dll, recycle_package, recycle_selected_mod, recycle_unmanaged,
};
pub(crate) use staging::stage;
