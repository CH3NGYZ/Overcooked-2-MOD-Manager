//! 本地版本、绑定 Release 与卡片标签；按仓库汇总沿用同一判定。
use super::replacements::{replacement_release, replacement_targets};
use crate::models::*;
use std::cmp::Ordering;

pub(crate) fn collect_update_status(
    config: &AppConfig,
    installed: &[InstalledMod],
) -> Vec<UpdateStatus> {
    let replacements = replacement_targets(config, installed);
    config
        .repositories
        .iter()
        .filter(|repo| !is_developer_source(repo.source_id.as_deref()))
        .filter(|repo| {
            crate::config::mod_repository_is_available(config, repo, &config.region)
                || (repo.repository_group.is_some()
                    && installed.iter().any(|item| {
                        item.repository_id.as_ref() == Some(&repo.id)
                            && crate::config::explicit_repository::bound(
                                config,
                                repo,
                                item.package_id.as_deref(),
                                item.repository_binding.as_ref(),
                            )
                    }))
        })
        .map(|repo| {
            let representative = installed
                .iter()
                .zip(&replacements)
                .filter(|(item, replacement)| {
                    (repo.download_mode == ModDownloadMode::RepositoryFile
                        || (item.status != "not_release_asset"
                            && !item.is_dependency
                            && !item.release_companion
                            && !item.duplicate_cleanup_available
                            && item.status != "duplicate_lower_version"))
                        && (item.repository_ids.iter().any(|id| id == &repo.id)
                            || item.repository_id.as_deref() == Some(repo.id.as_str())
                            || replacement.is_some_and(|candidate| candidate.id == repo.id))
                })
                .reduce(|(best, best_replacement), (item, replacement)| {
                    let compared = local_update_version(item)
                        .zip(local_update_version(best))
                        .and_then(|(item, best)| {
                            crate::releases::compare_release_versions(item, best)
                        });
                    if compared == Some(Ordering::Greater)
                        || (local_update_version(best).is_none()
                            && local_update_version(item).is_some())
                    {
                        (item, replacement)
                    } else {
                        (best, best_replacement)
                    }
                });
            let local_mod = representative.map(|(item, _)| item);
            let local = local_mod.and_then(local_update_version).map(str::to_owned);
            if repo.download_mode == ModDownloadMode::RepositoryFile {
                return UpdateStatus {
                    repository_id: repo.id.clone(),
                    local_version: local,
                    remote_version: None,
                    state: "not_release_asset".into(),
                };
            }
            if repo.last_error.is_some() {
                return UpdateStatus {
                    repository_id: repo.id.clone(),
                    local_version: local,
                    remote_version: None,
                    state: "repository_unavailable".into(),
                };
            }
            let replacing = representative.is_some_and(|(_, replacement)| {
                replacement.is_some_and(|candidate| candidate.id == repo.id)
            });
            let (remote, state) = if let Some(item) = local_mod.filter(|_| replacing) {
                let release = replacement_release(repo, item);
                (
                    release.map(|release| release.tag_name.clone()),
                    replacement_update_state(repo, release, item).1,
                )
            } else {
                (
                    remote_update_version(repo, local_mod),
                    local_mod.map_or("unknown", |installed| {
                        mod_update_state(Some(repo), installed).1
                    }),
                )
            };
            UpdateStatus {
                repository_id: repo.id.clone(),
                local_version: local,
                remote_version: remote,
                state: state.into(),
            }
        })
        .collect()
}

fn update_asset<'a>(
    repo: &ModRepositoryConfig,
    release: &'a ReleaseInfo,
) -> Option<&'a ReleaseAsset> {
    crate::releases::select_install_asset(
        &crate::releases::RepositoryRequest::from(repo),
        &repo.asset_rules,
        release,
        None,
    )
}

fn replacement_update_state(
    repo: &ModRepositoryConfig,
    release: Option<&ReleaseInfo>,
    installed: &InstalledMod,
) -> (bool, &'static str) {
    if repo.last_error.is_some() {
        return (false, "repository_unavailable");
    }
    let Some((release, local)) = release.zip(local_update_version(installed)) else {
        return (false, "unknown");
    };
    if release.tag_name == local
        || !update_asset(repo, release).is_some_and(|asset| {
            std::path::Path::new(&asset.name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        })
    {
        return (false, "latest");
    }
    match crate::releases::compare_release_versions(&release.tag_name, local) {
        Some(Ordering::Greater) => (true, "update_available"),
        Some(_) => (false, "latest"),
        None => (false, "unknown"),
    }
}

pub(super) fn repository_remote_version(repo: &ModRepositoryConfig) -> Option<String> {
    if repo.download_mode == ModDownloadMode::RepositoryFile || repo.last_error.is_some() {
        return None;
    }
    unbound_release(repo).map(|release| {
        release
            .version
            .clone()
            .unwrap_or_else(|| release.tag_name.clone())
    })
}

fn unbound_release(repo: &ModRepositoryConfig) -> Option<&ReleaseInfo> {
    crate::releases::select_cached_release(
        &repo.cached_releases,
        None,
        repo.pinned_version.as_deref(),
    )
}

pub(super) fn repository_update_state(
    repo: Option<&ModRepositoryConfig>,
    installed_version: Option<&str>,
) -> (bool, &'static str) {
    let Some(repo) = repo else {
        return (false, "unbound");
    };
    if repo.download_mode == ModDownloadMode::RepositoryFile {
        return (false, "not_release_asset");
    }
    if repo.last_error.is_some() {
        return (false, "repository_unavailable");
    }
    if installed_version.is_some()
        && unbound_release(repo).is_some_and(|release| update_asset(repo, release).is_none())
    {
        return (false, "latest");
    }
    let remote = repository_remote_version(repo);
    match remote
        .as_deref()
        .zip(installed_version)
        .and_then(|(remote, local)| crate::releases::compare_release_versions(remote, local))
    {
        Some(Ordering::Greater) => (true, "update_available"),
        Some(_) => (false, "latest"),
        None => (false, "unknown"),
    }
}

pub(super) fn bound_release<'a>(
    repo: &'a ModRepositoryConfig,
    binding: &ModRepositoryBinding,
) -> Option<&'a crate::models::ReleaseInfo> {
    if repo.last_error.is_some() || !binding.matches_repository(repo) {
        return None;
    }
    let pin = repo.pinned_version.as_deref().map(|pin| {
        crate::releases::select_cached_release(&repo.cached_releases, None, Some(pin))
            .map(|release| release.tag_name.as_str())
    });
    repo.cached_releases.iter().find(|release| {
        if pin.is_some_and(|pin| pin != Some(release.tag_name.as_str())) {
            return false;
        }
        let prerelease = crate::releases::resolve_prerelease(
            release.api_prerelease,
            release.prerelease,
            Some(&release.tag_name),
        );
        !release.draft
            && match binding.channel {
                Channel::All => true,
                Channel::Stable => !prerelease,
                Channel::Beta => prerelease,
            }
    })
}

/// Preserve a Release's version for known unchanged DLL metadata. For legacy
/// manifests, a comparable disk version takes precedence in either direction;
/// there is no safe way to reconstruct what those packages originally contained.
pub(super) fn effective_local_version<'a>(
    binding_tag: &'a str,
    dll_version: Option<&'a str>,
    installed_dll_version: Option<&str>,
) -> Option<&'a str> {
    let same = |a: &str, b: &str| {
        a == b || crate::releases::compare_release_versions(a, b) == Some(Ordering::Equal)
    };
    let keep_tag = if let Some(baseline) = installed_dll_version.map(str::trim) {
        dll_version.map_or(baseline.is_empty(), |actual| same(baseline, actual))
    } else {
        dll_version.is_none_or(|dll| {
            crate::releases::compare_release_versions(dll, binding_tag)
                .is_none_or(|order| order == Ordering::Equal)
        })
    };
    if keep_tag {
        Some(binding_tag)
    } else {
        dll_version
    }
}

pub(super) fn binding_update_state(
    repo: Option<&ModRepositoryConfig>,
    binding: &ModRepositoryBinding,
    local: Option<&str>,
) -> (bool, &'static str) {
    let Some(repo) = repo else {
        return (false, "bound_repository_missing");
    };
    if repo.last_error.is_some() {
        return (false, "repository_unavailable");
    }
    let Some(release) = bound_release(repo, binding) else {
        return (false, "unknown");
    };
    let Some(local) = local else {
        return (false, "unknown");
    };
    if release.tag_name == local || update_asset(repo, release).is_none() {
        return (false, "latest");
    }
    // Exact tags also work for non-SemVer releases; comparable versions must
    // never turn an installed newer tag into a downgrade notification.
    // 沿用 Release 比较器：四段数字按 beta 序号处理，不套本地 DLL 的数字段排序。
    let update = match crate::releases::compare_release_versions(&release.tag_name, local) {
        Some(ordering) => ordering == Ordering::Greater,
        None if local == binding.tag => true,
        None => return (false, "unknown"),
    };
    if update {
        (true, "update_available")
    } else {
        (false, "latest")
    }
}

pub(crate) fn local_update_version(installed: &InstalledMod) -> Option<&str> {
    installed
        .update_version
        .as_deref()
        .or(installed.version.as_deref())
}

fn remote_update_version(
    repo: &ModRepositoryConfig,
    installed: Option<&InstalledMod>,
) -> Option<String> {
    match installed.and_then(|installed| installed.repository_binding.as_ref()) {
        Some(binding) => bound_release(repo, binding).map(|release| release.tag_name.clone()),
        None => repository_remote_version(repo),
    }
}

pub(super) fn mod_update_state(
    repo: Option<&ModRepositoryConfig>,
    installed: &InstalledMod,
) -> (bool, &'static str) {
    if repo.is_some_and(|repo| repo.download_mode == ModDownloadMode::RepositoryFile) {
        return (false, "not_release_asset");
    }
    if installed.release_companion
        || repo.is_some_and(|r| is_developer_source(r.source_id.as_deref()))
    {
        return (false, "installed");
    }
    let local = local_update_version(installed);
    match installed
        .repository_binding
        .as_ref()
        .filter(|binding| binding.is_valid())
    {
        Some(binding) => binding_update_state(repo, binding, local),
        None => repository_update_state(repo, local),
    }
}

pub(super) fn apply_mod_update_state(repo: Option<&ModRepositoryConfig>, item: &mut InstalledMod) {
    // Manifest coordinates cover every file in the package. When the source
    // identifies a primary plugin, a different GUID cannot stand in for it.
    item.release_companion = item.repository_binding.is_some()
        && repo.is_some_and(|repo| {
            if !repo.plugin_guid.trim().is_empty() && item.guid.is_some() {
                item.repository_identity_match != Some(RepositoryIdentityMatch::Guid)
            } else {
                (!repo.local_product_name.trim().is_empty()
                    || !repo.local_original_filename.trim().is_empty())
                    && item.repository_identity_match.is_none()
            }
        });
    let (update, status) = mod_update_state(repo, item);
    item.update_available = update;
    item.status = status.into();
}

fn unbound_label(config: &AppConfig, item: &InstalledMod) -> InstalledModStatusLabel {
    let guid = item.guid.as_deref();
    // A filtered, version-incompatible or bundled entry still counts as listed.
    // Keep historical repository installs distinct even if their entry disappeared.
    if guid.is_none_or(|guid| guid.trim().is_empty())
        || item.bundled_with_dll.is_some()
        || item.repository_binding.is_some()
        || item.repository_id.is_some()
        || !item.repository_ids.is_empty()
        || (item.package_id.is_some() && !item.manual_install)
        || config.repositories.iter().any(|repo| {
            super::binding::repository_declares_companion(repo, guid)
                || super::binding::repository_matches_identity(
                    repo,
                    guid,
                    item.product_name.as_deref(),
                    item.original_filename.as_deref(),
                )
        })
    {
        InstalledModStatusLabel::Unbound
    } else {
        InstalledModStatusLabel::Unlisted
    }
}

pub(super) fn refresh_status_labels(config: &AppConfig, mods: &mut [InstalledMod]) {
    let replacements = replacement_targets(config, mods);
    for (item, replacement) in mods.iter_mut().zip(replacements) {
        item.replacement_repository_id = replacement.map(|repo| repo.id.clone());
        if let Some(repo) = replacement {
            let (update, status) =
                replacement_update_state(repo, replacement_release(repo, item), item);
            item.update_available = update;
            item.status = status.into();
        }
        let mut labels = Vec::new();
        /*
         * 纯依赖 DLL（读不出 BepInPlugin）只标「依赖」，不再套用
         * 最新版/可更新/未绑定这些 MOD 语义 —— 它没有版本可比，
         * 把它当 MOD 展示会让包内文件数对不上。
         */
        if item.is_dependency {
            labels.push(InstalledModStatusLabel::Dependency);
            if !item.enabled {
                labels.push(InstalledModStatusLabel::Disabled);
            }
            item.update_available = false;
            item.status = "dependency".into();
            item.labels = labels;
            continue;
        }
        if item.update_available {
            labels.push(InstalledModStatusLabel::UpdateAvailable);
        } else {
            match item.status.as_str() {
                "latest" => labels.push(InstalledModStatusLabel::Latest),
                "not_release_asset" => labels.push(InstalledModStatusLabel::NotReleaseAsset),
                "unbound" => labels.push(unbound_label(config, item)),
                "bound_repository_missing" => {
                    labels.push(InstalledModStatusLabel::BoundRepositoryMissing)
                }
                "repository_unavailable" => {
                    labels.push(InstalledModStatusLabel::RepositoryUnavailable)
                }
                "unknown" => labels.push(InstalledModStatusLabel::Unknown),
                _ => {}
            }
        }
        if item.duplicate_guid {
            labels.push(InstalledModStatusLabel::Duplicate);
        }
        if item.duplicate_version {
            labels.push(InstalledModStatusLabel::MultipleCopies);
        }
        if item.duplicate_cleanup_available || item.status == "duplicate_lower_version" {
            labels.push(InstalledModStatusLabel::DuplicateLowerVersion);
        }
        if item.load_warning.as_deref().is_some_and(|warning| {
            warning != "mods.higherVersionPresent" || !item.duplicate_cleanup_available
        }) {
            labels.push(InstalledModStatusLabel::LoadWarning);
        }
        if !item.enabled {
            labels.push(InstalledModStatusLabel::Disabled);
        }
        item.labels = labels;
    }
}

#[cfg(test)]
mod tests;
