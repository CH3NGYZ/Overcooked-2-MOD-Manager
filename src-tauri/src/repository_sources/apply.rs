use crate::app_state::AppState;
use crate::archive;
use crate::models::{
    AppConfig, ModRepositoryBinding, RepositorySource, RepositorySourceImportResult,
};
use crate::repository_sources;
use crate::repository_sources::SourceLocation;
use crate::repository_sources::developer;
use crate::repository_sources::replacements;
use crate::repository_sources::source_address_key;
use chrono::Utc;
use std::collections::HashSet;
use uuid::Uuid;

pub(crate) async fn import_repository_source_into_config(
    state: &AppState,
    source_id: String,
    source_url: String,
    builtin_fallback: bool,
    force: bool,
) -> Result<RepositorySourceImportResult, String> {
    if crate::community::is_source(&source_id) {
        return Err("source.communityManaged".into());
    }
    log::info!("开始刷新仓库源：源={}", source_id);
    // Keep the trusted source tree until the complete document is available.
    // No configuration mutation or lock spans the network request.
    let selection = state.config.data_selection();
    let (mut source_url, official_root, parent_plan, network) = {
        let _cache_guard = state.repository_cache.lock().await;
        let _operation_guard = state
            .operation
            .lock()
            .map_err(|_| "lock.poisoned".to_string())?;
        let original_config = state.config.load_or_default();
        let Some(source) = original_config
            .repository_sources
            .iter()
            .find(|source| source.id == source_id)
        else {
            log::warn!("刷新仓库源失败：源不存在，源={}", source_id);
            return Err("source.sourceMissing".into());
        };
        if !crate::config::repository_source_is_available(
            &original_config,
            source,
            &original_config.region,
        ) {
            return Err("source.sourceMissing".into());
        }
        developer::check_active(&original_config, source)?;
        let official_root = replacements::is_official_root(&original_config, source);
        let official_address = official_root
            && crate::models::DataProvider::ALL
                .into_iter()
                .any(|provider| provider.document("mods.toml") == source_url);
        if (developer::managed(&source_id) && source.url != source_url)
            || (!source.url.trim().eq_ignore_ascii_case(source_url.trim()) && !official_address)
        {
            log::warn!("刷新仓库源失败：请求地址与当前配置不一致，源={}", source_id);
            return Err("source.addressMismatch".into());
        }
        // Legacy callers cannot bypass the official root failure gate.
        if builtin_fallback {
            return Err("source.noBuiltinFallback".into());
        }
        state.config.suspend_repository_replacements(&source_id);
        let source_url = source.url.clone();
        log::info!(
            "仓库源开始读取：源={}，地址={}，父源={}",
            source_id,
            repository_sources::safe_log_address(&source_url),
            source.parent_id.as_deref().unwrap_or("无")
        );
        (
            source_url,
            official_root,
            source.network_plan.clone(),
            original_config.network.clone(),
        )
    };
    let (document, selection, from_package) = if official_root {
        let root = state.config.official_root(force).await?;
        source_url = root.selection.0.document("mods.toml");
        (root.document, root.selection, true)
    } else {
        let location = SourceLocation::parse(&source_url).map_err(|error| {
            log::error!(
                "仓库源地址解析失败：源={}，错误类别={}",
                source_id,
                repository_sources::error_category(&error)
            );
            error.to_string()
        })?;
        let policy = state
            .config
            .load_or_default()
            .network_policy
            .map(Ok)
            .unwrap_or_else(crate::network_policy::NetworkPolicy::active)?;
        let document = match state
            .config
            .in_data_selection(
                selection,
                crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
                    let from_package = repository_sources::SourcePackage::active().is_some()
                        && repository_sources::package_document_path(&location).is_some();
                    let document = if developer::managed(&source_id) {
                        developer::load(&source_id, &location, &parent_plan, &network).await
                    } else {
                        repository_sources::load_document(&location, &parent_plan, &network).await
                    };
                    Ok(document.map(|document| (document, from_package)))
                }),
            )
            .await?
        {
            Ok(document) => document,
            Err(error) => {
                log::error!(
                    "仓库源读取失败：源={}，错误类别={}",
                    source_id,
                    repository_sources::error_category(&error)
                );
                // Preserve the IPC distinction for custom/child sources. Neither
                // error kind can change the provider outside the official gate.
                if matches!(error, crate::config::ConfigError::Read(_)) {
                    return Ok(RepositorySourceImportResult {
                        preview: None,
                        access_error: Some(error.to_string()),
                        builtin_fallback_available: false,
                    });
                }
                return Err(error.to_string());
            }
        };
        (document.0, selection, document.1)
    };
    // The root refresh may have replaced the network policy as well as its
    // package. Import/validation must use that new closure, not the entry copy.
    let policy = state
        .config
        .load_or_default()
        .network_policy
        .map(Ok)
        .unwrap_or_else(crate::network_policy::NetworkPolicy::active)?;
    let mut declarations = if from_package
        && document
            .repositories
            .iter()
            .any(|repo| !repo.replaces.is_empty())
    {
        state
            .config
            .in_data_selection(
                selection,
                crate::network_policy::NetworkPolicy::in_snapshot(policy.clone(), async {
                    Ok(repository_sources::SourcePackage::active()
                        .map(|package| {
                            replacements::verified_declarations(
                                &package,
                                selection.0,
                                &source_url,
                                &document.repositories,
                            )
                        })
                        .unwrap_or_default())
                }),
            )
            .await?
    } else {
        Default::default()
    };
    crate::network_policy::NetworkPolicy::in_snapshot(policy, async {
    let repositories = document
        .repositories
        .into_iter()
        .map(|mut repository| {
            // source_id in an exported configuration describes the author's
            // local manager state, so it is deliberately ignored here.
            repository.source_id = None;
            repository
        })
        .collect::<Vec<_>>();
    let is_developer = developer::managed(&source_id);
    let mut child_sources = document.repository_sources;
    child_sources.retain(|child| is_developer || !developer::managed(&child.id));
    let child_source_count = child_sources.len();
    let mut bundle = crate::models::ModRepositoryBundle {
        format: "oc2-mod-repository-bundle".into(),
        schema_version: 1,
        exported_at: Utc::now().to_rfc3339(),
        repositories,
        repository_sources: Vec::new(),
    };
    let _cache_guard = state.repository_cache.lock().await;
    let _operation_guard = state
        .operation
        .lock()
        .map_err(|_| "lock.poisoned".to_string())?;
    let mut config = state.config.load_or_default();
    if state.config.data_selection() != selection {
        return Err("source.addressMismatch".into());
    }
    // Recheck after the request: another action may have removed or replaced
    // this source while the network was in flight.
    let current_source = config.repository_sources.iter()
        .find(|source| source.id == source_id)
        .ok_or("source.sourceMissing")?;
    developer::check_active(&config, current_source)?;
    if !current_source.url.trim().eq_ignore_ascii_case(source_url.trim())
        || (is_developer && current_source.url != source_url)
    {
        return Err("source.addressMismatch".into());
    }
    let can_declare = from_package && current_source.url == source_url
        && replacements::is_authorized(&config, current_source, selection.1);
    let regional_mirror_source = can_declare && super::regional_mirrors::is_wloader_document(current_source);
    if can_declare {
        replacements::suppress_configured_originals(&mut declarations, &config, &source_id);
    } else {
        declarations.clear();
    }
    super::cache::clear_source_repositories(&mut config, &HashSet::from([source_id.clone()]));
    let parent_url = config
        .repository_sources
        .iter()
        .find(|source| source.id == source_id)
        .map(|source| source.url.trim().to_ascii_lowercase());
    let parent_builtin = config
        .repository_sources
        .iter()
        .find(|source| source.id == source_id)
        .is_some_and(|source| source.builtin);
    // A declaration ID owned by another source was assigned a local UUID on
    // import. Resolve it before stale detection so reorder-only refreshes keep
    // that source's identity, descendants and cached repositories.
    // Explicit declarations own their IDs even when they occur later or change
    // URLs. A recovered alias must never consume one of those sibling slots.
    let mut claimed_child_ids = child_sources.iter().map(|child| child.id.clone())
        .collect::<HashSet<_>>();
    for child in &mut child_sources {
        if !crate::community::is_source(&child.id)
            && config.repository_sources.iter().any(|source| {
                source.id == child.id && source.parent_id.as_deref() != Some(source_id.as_str())
            })
            && let Some(existing) = config.repository_sources.iter().find(|source| {
                source.parent_id.as_deref() == Some(source_id.as_str())
                    && !claimed_child_ids.contains(&source.id)
                    && source_address_key(&source.url, source.region.as_deref())
                        == source_address_key(&child.url, child.region.as_deref())
            })
        {
            child.id = existing.id.clone();
            claimed_child_ids.insert(child.id.clone());
        }
    }
    let declared_child_ids = child_sources
        .iter()
        .filter(|source| {
            parent_url
                .as_deref()
                .map(|url| !source.url.trim().eq_ignore_ascii_case(url))
                .unwrap_or(true)
        })
        .map(|source| source.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let stale_child_ids = config
        .repository_sources
        .iter()
        .filter(|source| source.parent_id.as_deref() == Some(source_id.as_str()))
        .filter(|source| !declared_child_ids.contains(source.id.as_str()))
        .map(|source| source.id.clone())
        .collect::<Vec<_>>();
    let mut removed_child_ids = stale_child_ids;
    let mut changed = true;
    while changed {
        changed = false;
        for source in &config.repository_sources {
            if let Some(parent_id) = source.parent_id.as_deref()
                && removed_child_ids.iter().any(|removed| removed == parent_id)
                && !removed_child_ids
                    .iter()
                    .any(|removed| removed == &source.id)
            {
                removed_child_ids.push(source.id.clone());
                changed = true;
            }
        }
    }
    if !removed_child_ids.is_empty() {
        config
            .repository_sources
            .retain(|source| !removed_child_ids.iter().any(|id| id == &source.id));
        super::cache::clear_source_repositories(
            &mut config,
            &removed_child_ids.iter().cloned().collect(),
        );
    }
    // Dedup against retained siblings' accepted addresses, including siblings
    // declared later whose old URL is being released in this refresh.
    let declared_addresses = child_sources.iter()
        .filter(|child| !crate::community::is_source(&child.id))
        .filter(|child| parent_url.as_deref()
            .map(|url| !child.url.trim().eq_ignore_ascii_case(url)).unwrap_or(true))
        .map(|child| (child.id.clone(), source_address_key(&child.url, child.region.as_deref())))
        .collect::<std::collections::HashMap<_, _>>();
    let mut ordered_child_ids = Vec::new();
    for child in child_sources {
        if crate::community::is_source(&child.id) {
            log::warn!("忽略源文档中的保留社区源标识：源={}", source_id);
            continue;
        }
        let child_url = child.url.trim().to_string();
        // Remote declarations cannot elevate their own privilege. An omitted
        // value inherits the parent; an explicit false cuts the chain, and
        // every descendant then remains non-builtin.
        let child_builtin = parent_builtin && child.builtin.unwrap_or(true);
        if parent_url
            .as_deref()
            .map(|url| child_url.eq_ignore_ascii_case(url))
            .unwrap_or(false)
        {
            continue;
        }
        if let Some(existing) = config.repository_sources.iter_mut().find(|source| {
            source.id == child.id && source.parent_id.as_deref() == Some(source_id.as_str())
        }) {
            // 声明里的 nickname 已是 zh-CN 兜底值，运行时镜像与多语言表一起写
            existing.nickname = child.nickname.trim().to_string();
            existing.nickname_i18n = child.nickname_i18n;
            existing.note_i18n = child.note_i18n;
            existing.url = child_url;
            existing.region = child.region.clone();
            existing.network_plan = child.network_plan.clone();
            existing.builtin = child_builtin;
            ordered_child_ids.push(existing.id.clone());
            continue;
        }
        if config.repository_sources.iter().any(|source| {
            let declared = (source.parent_id.as_deref() == Some(source_id.as_str()))
                .then(|| declared_addresses.get(&source.id)).flatten();
            declared.cloned().unwrap_or_else(|| source_address_key(&source.url, source.region.as_deref()))
                == source_address_key(&child_url, child.region.as_deref())
        }) {
            // Keep a single owner per URL and region, while allowing regional
            // variants of the same source file to coexist.
            continue;
        }
        let child_id = if config
            .repository_sources
            .iter()
            .any(|source| source.id == child.id)
        {
            Uuid::new_v4().to_string()
        } else {
            child.id.trim().to_string()
        };
        ordered_child_ids.push(child_id.clone());
        config.repository_sources.push(RepositorySource {
            note_i18n: child.note_i18n,
            network_plan: child.network_plan.clone(),
            id: child_id,
            nickname: child.nickname.trim().to_string(),
            nickname_i18n: child.nickname_i18n,
            url: child_url,
            region: child.region,
            builtin: child_builtin,
            parent_id: Some(source_id.clone()),
        });
    }
    // Rewrite only accepted direct-child slots. Descendants and other roots
    // keep their objects and relative order; request scheduling is unrelated.
    let ordered_children = ordered_child_ids.iter().filter_map(|id| {
        config.repository_sources.iter().find(|source| source.id == *id).cloned()
    }).collect::<Vec<_>>();
    let mut ordered_children = ordered_children.into_iter();
    for source in &mut config.repository_sources {
        if source.parent_id.as_deref() == Some(source_id.as_str())
            && ordered_child_ids.contains(&source.id)
        {
            *source = ordered_children.next().expect("accepted direct child");
        }
    }
    if can_declare {
        replacements::authorize_child_sources(&mut config, &source_id, &ordered_child_ids, selection.1);
    }
    let conflict = if is_developer {
        developer::filter_repositories(&config, &source_id, &mut bundle.repositories);
        "keep_both"
    } else {
        developer::yield_to_existing_sources(&mut config, &bundle.repositories);
        "overwrite"
    };
    let source_repository_keys = bundle.repositories.iter()
        .map(crate::config::export_key).collect::<HashSet<_>>();
    let preview = state.config.import_bundle(&mut config, &bundle, conflict);
    let mut used_ids = config
        .repositories
        .iter()
        .map(|repo| repo.id.clone())
        .collect::<HashSet<_>>();
    for repo in &mut config.repositories {
        let identity = crate::config::repo_key(repo);
        if !crate::community::is_repository(repo) && source_repository_keys.contains(&identity) {
            let key = crate::config::source_repository_key(&source_id, &identity);
            used_ids.remove(&repo.id);
            let previous_id = config.source_repository_ids.get(&key).or_else(|| {
                if !regional_mirror_source {
                    return None;
                }
                let historical = super::regional_mirrors::historical_primary_repo_key(repo)?;
                let historical = crate::config::source_repository_key(&source_id, &historical);
                config.source_repository_ids.get(&historical)
            });
            if let Some(previous_id) = previous_id
                && !used_ids.contains(previous_id)
            {
                repo.id = previous_id.clone();
                /*
                 * 把清理阶段暂存的 Release 缓存接回来。
                 *
                 * 不接的话，5 分钟缓存**永远命中不了**：整批刷新先删光仓库、
                 * 再从源文档重建，重建出来的是全新空仓库，于是每次刷新都把
                 * 整棵仓库树的 API 重打一遍（20+ 个仓库、几十个请求，还会撞
                 * Gitee 速率限制）。缓存本身没坏，只是被「重建」这件事丢了。
                 *
                 * ID 已由 `source_repository_ids` 保住，所以按 ID 取得到。
                 */
                if let Some(staged) = config.staged_release_cache.remove(previous_id) {
                    repo.cached_releases = staged.releases;
                    repo.cached_releases_complete = staged.cached_releases_complete;
                    repo.release_prerelease_metadata = staged.release_prerelease_metadata;
                    repo.releases_cached_at = staged.cached_at;
                    repo.releases_cache_expires_at = staged.expires_at;
                    repo.last_error = staged.last_error;
                }
            }
            used_ids.insert(repo.id.clone());
            config.source_repository_ids.insert(key, repo.id.clone());
            repo.source_id = Some(source_id.clone());
            if let Some(replaces) = declarations.remove(&identity).filter(|aliases| !aliases.is_empty()) {
                repo.replaces = replaces;
                repo.replaces_revision = Some(selection.1);
            }
        }
    }
    // 每次只应用一个源：仅移除上面已认领的条目，保留其他源尚未接回的缓存。
    // 当前没有批次末清表入口；未认领项也会随配置保存。
    state.config.save(&config).map_err(|error| {
        log::error!("仓库源刷新后保存配置失败：源={}，原因={}", source_id, error);
        error.to_string()
    })?;
    match crate::mod_changes::guard::check_unscoped_write(&state) {
        Ok(()) => sync_manifest_groups(&state, &config),
        Err(error) => log::warn!(
            "源已刷新，无法确认事务状态，未同步安装清单：源={source_id}，原因={error}"
        ),
    }
    log::info!(
        "仓库源刷新应用完成：源={}，仓库={}，新增={}，重复={}，冲突={}，子源声明={}，移除旧子源={}，结果有效={}",
        source_id,
        bundle.repositories.len(),
        preview.additions.len(),
        preview.duplicates.len(),
        preview.conflicts.len(),
        child_source_count,
        removed_child_ids.len(),
        preview.valid
    );
    Ok(RepositorySourceImportResult {
        preview: Some(preview),
        access_error: None,
        builtin_fallback_available: false,
    })
    }).await
}

/// 把安装清单里的分组快照同步成仓库当前的分组，只在真正变化时写文件。
///
/// 仓库源是权威数据源：清单里的分组只是缓存。这里在源文档刷新成功、
/// 配置已是最新内容后调用，因此不会出现「刚启动还没刷新 → 分类被清空」。
///
/// 同时补齐旧版本升级遗留的缺失字段：
///   - `group_i18n` / `group` 为空（旧清单）→ 从当前仓库补全
///   - `repository_binding` 缺失（更旧的清单）→ 按仓库 + release_tag 重建，
///     没有 release_tag 的 RAW 安装则留空（它本来就没有版本绑定）
fn sync_manifest_groups(state: &AppState, config: &AppConfig) {
    let manifest_dir = state.config.manifests_dir();
    let manifests = archive::read_manifests(&manifest_dir);
    let mut updated = 0usize;
    for mut manifest in manifests {
        if manifest.is_manual() {
            continue;
        }
        let Some(repository) = config
            .repositories
            .iter()
            .find(|repo| repo.id == manifest.repository_id)
        else {
            continue;
        };

        // 清单现在只存 i18n 快照，比较时也只看它
        let group_changed = manifest.group_i18n != repository.group_i18n;
        /*
         * 包名的多语言快照也要同步：仓库名改了之后，MOD 管理页的分组标题
         * 会更新，但包名停在上次安装时的旧翻译，两边对不上。
         * 只在仓库确实提供了 name_i18n 时才覆盖，避免把手工补的名字抹掉。
         */
        let package_names = archive::repository_package_names(repository);
        let name_changed = !package_names.is_empty() && manifest.package_name_i18n != package_names;
        // 旧清单没有版本绑定：能用 release_tag 重建就补上
        let binding_missing = manifest.repository_binding.is_none()
            && !manifest.release_tag.trim().is_empty()
            && repository.download_mode == crate::models::ModDownloadMode::Release;
        let binding = manifest
            .repository_binding
            .clone()
            .or_else(|| ModRepositoryBinding::from_release(repository, &manifest.release_tag));
        let legacy_prerelease = manifest.prerelease
            || binding
                .as_ref()
                .filter(|binding| {
                    binding.matches_identity(repository) && binding.tag == manifest.release_tag
                })
                .and_then(|_| {
                    repository
                        .cached_releases
                        .iter()
                        .find(|release| release.tag_name == manifest.release_tag)
                })
                .is_some_and(|release| release.prerelease);
        // The same exact-identity resolver used by scan/rebind can both fill a
        // legacy marker and clear it after an explicit platform false verdict.
        let prerelease = binding.as_ref().map_or(manifest.prerelease, |binding| {
            crate::mods::installed_prerelease(
                config,
                Some(binding),
                legacy_prerelease,
                Some(&binding.tag),
            )
        });
        let prerelease_changed = prerelease != manifest.prerelease;
        if !group_changed && !name_changed && !binding_missing && !prerelease_changed {
            continue;
        }

        if group_changed {
            log::info!(
                "更新安装清单分组快照：仓库={}，旧分组语言数={}，新分组语言数={}",
                manifest.repository_id,
                manifest.group_i18n.len(),
                repository.group_i18n.len()
            );
            manifest.group_i18n = repository.group_i18n.clone();
        }
        if name_changed {
            manifest.package_name_i18n = package_names;
            log::info!(
                "更新安装清单仓库名快照：仓库={}，语言数={}",
                manifest.repository_id,
                repository.name_i18n.len()
            );
        }
        if binding_missing {
            manifest.repository_binding =
                ModRepositoryBinding::from_release(repository, &manifest.release_tag);
            log::info!(
                "补齐安装清单版本绑定：仓库={}，标签={}",
                manifest.repository_id,
                manifest.release_tag
            );
        }
        if prerelease_changed {
            manifest.prerelease = prerelease;
            log::info!(
                "更新安装清单预发布标记：仓库={}，标签={}，预发布={}",
                manifest.repository_id,
                manifest.release_tag,
                prerelease
            );
        }
        if let Err(error) = archive::write_manifest(&manifest_dir, &manifest) {
            log::warn!(
                "更新安装清单失败：仓库={}，原因={}",
                manifest.repository_id,
                error
            );
            continue;
        }
        updated += 1;
    }
    if updated > 0 {
        log::info!("安装清单分组快照更新完成：数量={}", updated);
    }
}

#[cfg(test)]
mod repository_source_refresh_tests;

#[cfg(test)]
mod manifest_prerelease_tests;

#[cfg(test)]
mod source_order_tests;
