//! Port of legacy `src/steam_workshop_sync.h/.cpp`.
//!
//! Pure subscription reconciliation model shared by the Steam Workshop
//! source and runtime.

use std::collections::HashSet;

use crate::widget_package::{InstalledPackage, PackageDetails};

/// Snapshot of the user's Workshop subscriptions and installable items.
#[derive(Debug, Clone, Default)]
pub struct SteamWorkshopSubscriptionSnapshot {
    pub authoritative: bool,
    pub subscribed_published_file_ids: Vec<String>,
    pub installable: Vec<PackageDetails>,
    pub error: String,
}

/// Kind of reconciliation action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamWorkshopSyncActionKind {
    Install,
    Update,
    Uninstall,
}

/// One reconciliation action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamWorkshopSyncAction {
    pub kind: SteamWorkshopSyncActionKind,
    pub package_id: String,
    pub external_item_id: String,
    pub version: String,
}

impl Default for SteamWorkshopSyncAction {
    fn default() -> Self {
        Self {
            kind: SteamWorkshopSyncActionKind::Install,
            package_id: String::new(),
            external_item_id: String::new(),
            version: String::new(),
        }
    }
}

/// Result of planning subscription reconciliation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamWorkshopSyncPlan {
    pub actions: Vec<SteamWorkshopSyncAction>,
    pub conflicts: Vec<String>,
}

/// Outcome counters of applying a sync plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamWorkshopSyncResult {
    pub installed: i32,
    pub updated: i32,
    pub uninstalled: i32,
    pub errors: Vec<String>,
}

impl SteamWorkshopSyncResult {
    /// Mirrors `SteamWorkshopSyncResult::Changed`.
    pub fn changed(&self) -> bool {
        self.installed != 0 || self.updated != 0 || self.uninstalled != 0
    }
}

fn digits_only(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit())
}

/// Extracts the numeric published file id prefix from an external item id.
pub fn steam_published_file_id(external_item_id: &str) -> String {
    let separator = external_item_id.find('@');
    let id = match separator {
        Some(index) => &external_item_id[..index],
        None => external_item_id,
    };
    if digits_only(id) {
        id.to_owned()
    } else {
        String::new()
    }
}

/// Mirrors `BuildSteamWorkshopSyncPlan`.
pub fn build_steam_workshop_sync_plan(
    installed: &[InstalledPackage],
    snapshot: &SteamWorkshopSubscriptionSnapshot,
) -> SteamWorkshopSyncPlan {
    let mut plan = SteamWorkshopSyncPlan::default();
    if !snapshot.authoritative {
        return plan;
    }

    let subscribed: HashSet<&str> = snapshot
        .subscribed_published_file_ids
        .iter()
        .map(String::as_str)
        .collect();
    let mut scheduled_removal: HashSet<&str> = HashSet::new();
    for package in installed {
        if package.source.provider_id != "steam-workshop" {
            continue;
        }
        let published_file_id = steam_published_file_id(&package.source.external_item_id);
        if !published_file_id.is_empty() && subscribed.contains(published_file_id.as_str()) {
            continue;
        }
        if scheduled_removal.insert(package.manifest.id.as_str()) {
            plan.actions.push(SteamWorkshopSyncAction {
                kind: SteamWorkshopSyncActionKind::Uninstall,
                package_id: package.manifest.id.clone(),
                external_item_id: package.source.external_item_id.clone(),
                version: package.manifest.version.clone(),
            });
        }
    }

    let mut planned_packages: HashSet<&str> = HashSet::new();
    for available in &snapshot.installable {
        let published_file_id = steam_published_file_id(&available.source.external_item_id);
        if available.source.provider_id != "steam-workshop"
            || published_file_id.is_empty()
            || !subscribed.contains(published_file_id.as_str())
        {
            continue;
        }
        if !planned_packages.insert(available.manifest.id.as_str()) {
            plan.conflicts.push(format!(
                "{}: multiple subscribed Workshop items expose the same package ID",
                available.manifest.id
            ));
            continue;
        }

        let mut package_id_exists = false;
        let mut same_workshop_item_exists = false;
        let mut requested_version_exists = false;
        for package in installed {
            if package.manifest.id != available.manifest.id {
                continue;
            }
            package_id_exists = true;
            if package.source.provider_id != "steam-workshop"
                || package.source.external_item_id != available.source.external_item_id
            {
                continue;
            }
            same_workshop_item_exists = true;
            if package.manifest.version == available.manifest.version {
                requested_version_exists = true;
            }
        }
        if same_workshop_item_exists {
            if !requested_version_exists {
                plan.actions.push(SteamWorkshopSyncAction {
                    kind: SteamWorkshopSyncActionKind::Update,
                    package_id: available.manifest.id.clone(),
                    external_item_id: available.source.external_item_id.clone(),
                    version: available.manifest.version.clone(),
                });
            }
            continue;
        }
        if !package_id_exists || scheduled_removal.contains(available.manifest.id.as_str()) {
            plan.actions.push(SteamWorkshopSyncAction {
                kind: SteamWorkshopSyncActionKind::Install,
                package_id: available.manifest.id.clone(),
                external_item_id: available.source.external_item_id.clone(),
                version: available.manifest.version.clone(),
            });
            continue;
        }
        plan.conflicts.push(format!(
            "{}: an installed package already owns this package ID",
            available.manifest.id
        ));
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget_package::PackageSourceRef;

    fn installed_package(
        id: &str,
        version: &str,
        provider: &str,
        item: &str,
    ) -> InstalledPackage {
        InstalledPackage {
            manifest: crate::widget_package::PackageManifest {
                id: id.to_owned(),
                version: version.to_owned(),
                ..Default::default()
            },
            source: PackageSourceRef {
                provider_id: provider.to_owned(),
                external_item_id: item.to_owned(),
            },
            enabled: true,
            active: true,
            ..Default::default()
        }
    }

    fn available_package(id: &str, version: &str, item: &str) -> PackageDetails {
        PackageDetails {
            manifest: crate::widget_package::PackageManifest {
                id: id.to_owned(),
                version: version.to_owned(),
                ..Default::default()
            },
            source: PackageSourceRef {
                provider_id: "steam-workshop".to_owned(),
                external_item_id: item.to_owned(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn published_file_id_extracts_numeric_prefix() {
        assert_eq!(steam_published_file_id("12345@2"), "12345");
        assert_eq!(steam_published_file_id("12345"), "12345");
        assert_eq!(steam_published_file_id("abc"), "");
        assert_eq!(steam_published_file_id(""), "");
        assert_eq!(steam_published_file_id("12a@1"), "");
    }

    #[test]
    fn non_authoritative_snapshot_plans_nothing() {
        let snapshot = SteamWorkshopSubscriptionSnapshot::default();
        assert!(build_steam_workshop_sync_plan(&[], &snapshot)
            .actions
            .is_empty());
    }

    #[test]
    fn plans_install_update_uninstall_and_conflicts() {
        let installed = vec![
            installed_package("keep", "1.0", "steam-workshop", "100"),
            installed_package("remove", "1.0", "steam-workshop", "200"),
            installed_package("update", "1.0", "steam-workshop", "300@1"),
            installed_package("owned", "1.0", "local", "x"),
        ];
        let snapshot = SteamWorkshopSubscriptionSnapshot {
            authoritative: true,
            subscribed_published_file_ids: vec![
                "100".to_owned(),
                "300".to_owned(),
                "400".to_owned(),
                "500".to_owned(),
            ],
            installable: vec![
                available_package("update", "2.0", "300@1"),
                available_package("fresh", "1.0", "400@1"),
                available_package("owned", "1.0", "500@1"),
            ],
            error: String::new(),
        };
        let plan = build_steam_workshop_sync_plan(&installed, &snapshot);
        let kinds: Vec<_> = plan
            .actions
            .iter()
            .map(|a| (a.kind, a.package_id.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (SteamWorkshopSyncActionKind::Uninstall, "remove"),
                (SteamWorkshopSyncActionKind::Update, "update"),
                (SteamWorkshopSyncActionKind::Install, "fresh"),
            ]
        );
        assert_eq!(plan.conflicts.len(), 1);
        assert!(plan.conflicts[0].contains("owned"));

        let result = SteamWorkshopSyncResult {
            uninstalled: 1,
            ..Default::default()
        };
        assert!(result.changed());
        assert!(!SteamWorkshopSyncResult::default().changed());
    }
}
