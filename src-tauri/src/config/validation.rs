//! 仓库定义和关系版本范围校验。

use super::ConfigError;
use super::availability::validate_repository_platform;
use super::availability::validate_repository_region;
use crate::models::*;
use std::collections::HashSet;
use std::path::Path;

pub(crate) fn validate_mod_repository(repo: &ModRepositoryExport) -> Result<(), ConfigError> {
    crate::network_policy::NetworkPolicy::active()
        .and_then(|policy| policy.validate_selection(&repo.provider, repo.kind, &repo.network_plan))
        .map_err(ConfigError::Invalid)?;
    validate_repository_region(repo.region.as_deref())?;
    validate_repository_platform(repo.platform.as_deref(), &repo.name)?;
    crate::releases::repository_coordinates(&repo.username, &repo.repository).map_err(|error| {
        ConfigError::Invalid(crate::locale_tag::with_params(
            "config.homepageInvalid",
            &[("repo", &repo.name), ("reason", &error.to_string())],
        ))
    })?;
    if Path::new(&repo.install_target).is_absolute()
        || repo
            .install_target
            .split(['/', '\\'])
            .any(|part| part == "..")
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.installTargetUnsafe",
            &[("repo", &repo.name.to_string())],
        )));
    }
    match repo.download_mode {
        ModDownloadMode::Release => {
            if repo.asset_rules.is_empty()
                || repo
                    .asset_rules
                    .iter()
                    .any(|rule| rule.value.trim().is_empty())
            {
                return Err(ConfigError::Invalid("config.assetRuleRequired".into()));
            }
        }
        ModDownloadMode::RepositoryFile => {
            crate::releases::repository_file_url(
                &repo.provider,
                &repo.username,
                &repo.repository,
                &repo.branch,
                &repo.file_path,
            )
            .map_err(|error| ConfigError::Invalid(error.to_string()))?;
            if repo
                .asset_rules
                .iter()
                .any(|rule| rule.rule_type != AssetRuleType::Exact)
            {
                return Err(ConfigError::Invalid(
                    "config.fileModeExactAssetsOnly".into(),
                ));
            }
        }
    }
    if !repo.version_regex.trim().is_empty()
        && regex::Regex::new(repo.version_regex.trim()).is_err()
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.versionRegexInvalid",
            &[("repo", &repo.name.to_string())],
        )));
    }
    if repo.repository_group.as_deref().is_some_and(|group| {
        group.trim().is_empty() || group.len() > 128 || group.chars().any(char::is_control)
    }) {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "source.tomlInvalid",
            &[("reason", "repository_group 无效")],
        )));
    }
    if repo
        .cross_region_for
        .as_deref()
        .is_some_and(|region| repo.repository_group.is_none() || !matches!(region, "cn" | "global"))
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "source.tomlInvalid",
            &[(
                "reason",
                "cross_region_for 仅可用于仓库组，取值为 cn 或 global",
            )],
        )));
    }
    validate_release_asset_digests(repo)?;
    validate_bundled_plugin_guids(&repo.name, &repo.plugin_guid, &repo.bundled_plugin_guids)?;
    validate_repository_replacements(repo)?;
    validate_mod_relations(&repo.relations, repo)?;
    // 每个命中的版本表整体替换默认关系，组名和默认候选只在各自表内有效。
    for entry in &repo.release_relations {
        validate_release_override(&entry.version, &repo.name)?;
        validate_mod_relations(&entry.relations, repo)?;
    }
    Ok(())
}

pub(crate) fn validate_release_asset_digests(
    repo: &ModRepositoryExport,
) -> Result<(), ConfigError> {
    if !repo.release_asset_digests.is_empty()
        && (repo.download_mode != ModDownloadMode::Release
            || repo.release_asset_digests.iter().any(|(tag, digests)| {
                tag.trim().is_empty()
                    || tag.chars().any(char::is_control)
                    || digests.is_empty()
                    || digests.iter().any(|(name, digest)| {
                        name.trim().is_empty()
                            || name.contains(['/', '\\'])
                            || name.chars().any(char::is_control)
                            || crate::archive::normalize_sha256(digest).is_none()
                    })
            }))
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "source.tomlInvalid",
            &[(
                "reason",
                "release_asset_digests 需要有效的 Release 标签、附件名和 SHA-256",
            )],
        )));
    }
    Ok(())
}

fn validate_mod_relations(
    relations: &[RepositoryRelation],
    repo: &ModRepositoryExport,
) -> Result<(), ConfigError> {
    let mut groups = std::collections::HashMap::new();
    for relation in relations {
        validate_relation(relation, &repo.name, &repo.plugin_guid)?;
        if relation.group.is_empty() {
            continue;
        }
        let group = relation.group.as_str();
        let (optional, has_default, guids) = groups
            .entry(group)
            .or_insert_with(|| (relation.optional, false, HashSet::new()));
        let invalid = |reason: &str| {
            ConfigError::Invalid(crate::locale_tag::with_params(
                "source.tomlInvalid",
                &[(
                    "reason",
                    &format!("{}: group `{group}`: {reason}", repo.name),
                )],
            ))
        };
        if *optional != relation.optional {
            return Err(invalid("同组的 optional 必须一致"));
        }
        if !guids.insert(relation.guid.trim().to_ascii_lowercase()) {
            return Err(invalid("同组不能重复声明相同的 guid（忽略大小写）"));
        }
        if *has_default && relation.install_by_default {
            return Err(invalid("同组最多只能有一个 install_by_default = true"));
        }
        *has_default |= relation.install_by_default;
    }
    Ok(())
}

fn valid_plugin_guid(guid: &str) -> bool {
    !guid.trim().is_empty() && guid.trim().len() <= 256 && !guid.chars().any(char::is_control)
}

fn validate_repository_replacements(repo: &ModRepositoryExport) -> Result<(), ConfigError> {
    if repo.replaces.is_empty() {
        return Ok(());
    }
    let invalid = |reason: &str| {
        ConfigError::Invalid(crate::locale_tag::with_params(
            "source.tomlInvalid",
            &[("reason", &format!("{}: replaces: {reason}", repo.name))],
        ))
    };
    if repo.download_mode != ModDownloadMode::Release || !valid_plugin_guid(&repo.plugin_guid) {
        return Err(invalid(
            "expected a Release repository with a primary plugin_guid",
        ));
    }
    let mut seen = HashSet::new();
    for old in &repo.replaces {
        let (username, repository) =
            crate::releases::repository_coordinates(&old.username, &old.repository)
                .map_err(|_| invalid("invalid old repository coordinates"))?;
        if username != old.username || repository != old.repository {
            return Err(invalid(
                "old repository coordinates must not contain surrounding whitespace",
            ));
        }
        if old.channel != repo.channel
            || old.matches_identity(&repo.provider, repo.username.trim(), repo.repository.trim())
            || !seen.insert(super::identity::repository_address_key(
                &old.provider,
                &old.username,
                &old.repository,
                None,
            ))
        {
            return Err(invalid(
                "expected distinct old repositories in the target channel",
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_bundled_plugin_guids(
    repo: &str,
    primary: &str,
    bundled: &[String],
) -> Result<(), ConfigError> {
    if bundled.is_empty() {
        return Ok(());
    }
    if !valid_plugin_guid(primary) {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.bundledPluginPrimaryRequired",
            &[("repo", repo)],
        )));
    }
    let mut seen = HashSet::from([primary.trim().to_ascii_lowercase()]);
    for (index, guid) in bundled.iter().enumerate() {
        if !valid_plugin_guid(guid) || !seen.insert(guid.trim().to_ascii_lowercase()) {
            return Err(ConfigError::Invalid(crate::locale_tag::with_params(
                "config.bundledPluginGuidInvalid",
                &[("repo", repo), ("index", &(index + 1).to_string())],
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_map_relation(
    relation: &RepositoryRelation,
    map_name: &str,
) -> Result<(), ConfigError> {
    validate_relation_for(relation, map_name, None)
}

pub(super) fn validate_relation(
    relation: &RepositoryRelation,
    repository_name: &str,
    owner_guid: &str,
) -> Result<(), ConfigError> {
    validate_relation_for(relation, repository_name, Some(owner_guid))
}

/// Maps historically allowed `requires + prerelease`; MOD sources never did.
/// MOD self-conflicts must distinguish the stable and prerelease channels.
fn validate_relation_for(
    relation: &RepositoryRelation,
    repository_name: &str,
    owner_guid: Option<&str>,
) -> Result<(), ConfigError> {
    let kind = relation.kind.as_str();
    let target = relation.target_name().trim();
    let target_count = usize::from(!relation.guid.is_empty())
        + usize::from(relation.map_id.is_some())
        + usize::from(relation.filename.is_some());
    if target_count != 1 || target.is_empty() || target.chars().any(char::is_control) {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationMissingGuid",
            &[("repo", repository_name), ("kind", kind)],
        )));
    }
    if !relation.group.is_empty() || relation.install_by_default {
        if owner_guid.is_none()
            || relation.kind != RelationKind::Requires
            || !valid_plugin_guid(&relation.guid)
            || relation.group.trim().is_empty()
            || relation.group.chars().any(char::is_control)
        {
            return Err(ConfigError::Invalid(crate::locale_tag::with_params(
                "source.tomlInvalid",
                &[(
                    "reason",
                    &format!(
                        "{repository_name}: group 和 install_by_default 仅支持 MOD 的 requires + guid 规则，且 group 必须非空"
                    ),
                )],
            )));
        }
    }
    if relation.optional && relation.kind != RelationKind::Requires {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationOptionalUnsupported",
            &[
                ("repo", repository_name),
                ("kind", kind),
                ("guid", relation.guid.trim()),
            ],
        )));
    }
    if owner_guid.is_some()
        && relation.prerelease.is_some()
        && relation.kind == RelationKind::Requires
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationRequiresPrerelease",
            &[("repo", repository_name), ("guid", relation.guid.trim())],
        )));
    }
    if let Some(locations) = &relation.location
        && relation.filename.is_none()
        && (relation.kind != RelationKind::Conflicts
            || crate::models::normalize_conflict_locations(locations).is_none())
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationLocationInvalid",
            &[
                ("repo", repository_name),
                ("guid", relation.guid.trim()),
                ("value", &locations.join(", ")),
            ],
        )));
    }
    if relation
        .hash
        .as_deref()
        .is_some_and(|hash| relation.filename.is_none() || !crate::file_relation_hash::valid(hash))
    {
        return Err(ConfigError::Invalid(
            "hash 仅用于 filename 关系，必须是 64 位十六进制 SHA-256".into(),
        ));
    }
    if relation.filename.is_some()
        && crate::mod_changes::map_file_conflicts::filename_paths(relation).is_err()
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationLocationInvalid",
            &[
                ("repo", repository_name),
                ("guid", relation.target_name()),
                (
                    "value",
                    &relation.location.as_deref().unwrap_or_default().join(", "),
                ),
            ],
        )));
    }
    if relation.kind != RelationKind::Requires
        && relation.prerelease.is_none()
        && owner_guid.is_some_and(|guid| {
            !guid.trim().is_empty() && relation.guid.trim().eq_ignore_ascii_case(guid.trim())
        })
    {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationSelfGuid",
            &[("repo", repository_name), ("kind", kind)],
        )));
    }
    if let Err(problem) = check_version_spec(relation.version.trim()) {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            match problem {
                // 写反的区间（`>=2.0,<1.0`）永远命中不到版本，报「区间无效」
                VersionSpecProblem::EmptyInterval => "config.relationRangeInvalid",
                VersionSpecProblem::Unparsable => "config.relationValueInvalid",
            },
            &[
                ("repo", repository_name),
                ("kind", kind),
                ("guid", relation.target_name()),
                ("value", relation.version.trim()),
            ],
        )));
    }
    Ok(())
}

/// 版本区间校验的两种失败：读不懂，或者读懂了但永远匹配不到版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VersionSpecProblem {
    Unparsable,
    EmptyInterval,
}

/// 解析并验证一段版本区间；空串表示不限版本，合法。
///
/// 抽成一处是因为关系条目与按版本覆盖表要同一条判据，只是提示文案不同。
pub(crate) fn check_version_spec(spec: &str) -> Result<(), VersionSpecProblem> {
    let range = crate::version_range::VersionRange::parse(spec)
        .map_err(|_| VersionSpecProblem::Unparsable)?;
    if range.is_empty_interval(crate::releases::compare_release_versions) {
        return Err(VersionSpecProblem::EmptyInterval);
    }
    Ok(())
}

/// 覆盖表的版本区间：必须解析得出来，并且不能是「不限」。
///
/// 不写区间等于让它匹配任何版本，效果与直接改 `relations` 相同，但作者
/// 会以为自己限定了范围 —— 这种「以为写了对配置」的错误在导入阶段拒绝。
fn validate_release_override(spec: &str, repository_name: &str) -> Result<(), ConfigError> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err(ConfigError::Invalid(crate::locale_tag::with_params(
            "config.relationsEmpty",
            &[("repo", repository_name)],
        )));
    }
    match check_version_spec(spec) {
        Ok(()) => Ok(()),
        Err(problem) => Err(ConfigError::Invalid(crate::locale_tag::with_params(
            match problem {
                VersionSpecProblem::EmptyInterval => "config.relationsRangeInvalid",
                VersionSpecProblem::Unparsable => "config.relationsValueInvalid",
            },
            &[("repo", repository_name), ("value", spec)],
        ))),
    }
}
