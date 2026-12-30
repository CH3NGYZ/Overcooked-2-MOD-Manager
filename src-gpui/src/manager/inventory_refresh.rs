//! Replay invalidations once the transaction and its cleanup release the host.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Scope {
    Maps,
    Mods,
}

impl Scope {
    fn for_command(command: &str) -> Option<Self> {
        match command {
            "get_local_mods" => Some(Self::Mods),
            "get_level_sets" => Some(Self::Maps),
            _ => None,
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Mods => "get_local_mods",
            Self::Maps => "get_level_sets",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum InventoryRefresh {
    #[default]
    Idle,
    Deferred(Scope),
    Running,
}

impl Manager {
    pub(super) fn defer_inventory_refresh(&mut self, scope: Scope) {
        let scope = match self.inventory_refresh {
            InventoryRefresh::Deferred(previous) => previous.max(scope),
            _ => scope,
        };
        self.inventory_refresh = InventoryRefresh::Deferred(scope);
    }

    pub(super) fn should_defer_inventory_load(&mut self, command: &str) -> bool {
        let Some(scope) = Scope::for_command(command) else {
            return false;
        };
        if self.change_protects_preview() {
            // These scans can enqueue map conversions. Turning a fresh review
            // or cleanup into a full inventory reload is not safe.
            self.defer_inventory_refresh(scope);
            return true;
        }
        scope == Scope::Maps
            && matches!(
                self.inventory_refresh,
                InventoryRefresh::Deferred(Scope::Mods)
            )
    }

    pub(super) fn inventory_load_started(&mut self, command: &str) {
        let Some(scope) = Scope::for_command(command) else {
            return;
        };
        if matches!(self.inventory_refresh, InventoryRefresh::Deferred(needed) if scope >= needed) {
            self.inventory_refresh = InventoryRefresh::Running;
            if scope == Scope::Mods
                && let Some(rows) = self.data.get_mut(command).and_then(Value::as_object_mut)
            {
                // Keep the existing rows visible, but never reuse a generation
                // that the host invalidated, even if its refresh fails.
                rows.remove("generation");
            }
        }
    }

    pub(super) fn revalidating_inventory(&self) -> bool {
        !matches!(self.inventory_refresh, InventoryRefresh::Idle)
    }

    pub(super) fn flush_inventory_refresh(&mut self) {
        if !self.revalidating_inventory()
            || self.updates.locked
            || self.exiting()
            || self.change_protects_preview()
            || self.busy("get_local_mods")
            || self.busy("get_level_sets")
        {
            return;
        }
        if let InventoryRefresh::Deferred(scope) = self.inventory_refresh {
            let command = if scope == Scope::Maps && !self.data.contains_key("get_local_mods") {
                "get_local_mods"
            } else {
                scope.command()
            };
            self.load(command);
            if self.busy(command) {
                return;
            }
        }
        self.inventory_refresh = InventoryRefresh::Idle;
    }
}
