//! Expand only explicit MOD repository arrays. The rest of the pipeline still
//! sees ordinary, independently validated repositories in declaration order.
use super::{MAX_SOURCE_BYTES, ModRepositoryExport, SourceLocation, relation_tables};
use crate::config::{export_key, repository_address_key};
use crate::models::{ModDownloadMode, NetworkPlanSelection};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use toml::{Table, Value};

#[cfg(test)]
mod tests;

const COORDINATES: [&str; 3] = ["provider", "username", "repository"];

pub(super) fn check_tables(root: &toml_edit::Table) -> Result<(), String> {
    let Some(entries) = root.get("mods") else {
        return Ok(());
    };
    for entry in entries.as_array_of_tables().ok_or("mods 必须使用数组表")? {
        let Some(members) = entry.get("repositories") else {
            relation_tables::check_namespace(entry, relation_tables::MOD)?;
            continue;
        };
        let members = members
            .as_array_of_tables()
            .ok_or("请使用 [[mods.repositories]]")?;
        for key in COORDINATES.into_iter().chain([
            "release_asset_digests",
            "release_prerelease_metadata",
            "replaces",
        ]) {
            if entry.contains_key(key) {
                return Err(format!("{key} 必须单独写在每个 [[mods.repositories]] 中"));
            }
        }
        for member in members {
            relation_tables::check_namespace(member, relation_tables::MOD)?;
            for (key, _) in member {
                if !COORDINATES.contains(&key)
                    && !matches!(
                        key,
                        "region"
                            | "platform"
                            | "enabled"
                            | "download_mode"
                            | "branch"
                            | "file_path"
                            | "channel"
                            | "max_release_count"
                            | "max_release"
                            | "download_threads"
                            | "network_plan"
                            | "version_regex"
                            | "relations"
                            | "asset_rules"
                            | "release_asset_digests"
                            | "release_prerelease_metadata"
                            | "replaces"
                            | "local_original_filename"
                            | "local_product_name"
                            | "install_target"
                    )
                {
                    return Err(format!("不支持 mods.repositories.{key}"));
                }
            }
        }
        let mut common = entry.clone();
        common.remove("repositories");
        relation_tables::check_namespace(&common, relation_tables::MOD)?;
    }
    Ok(())
}

// Normalize within each declaration before inheritance so opposite spellings
// can override each other without silently accepting a duplicate in one scope.
fn normalize_release_limit(table: &mut Table) -> Result<(), String> {
    if let Some(limit) = table.remove("max_release") {
        if table.insert("max_release_count".into(), limit).is_some() {
            return Err("max_release and max_release_count are mutually exclusive".into());
        }
    }
    Ok(())
}

fn decode(table: Table) -> Result<ModRepositoryExport, String> {
    Value::Table(table)
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())
}

// Use logical package paths across official mirrors. Never expose a custom
// source URL, or make a group depend on translations, tag history or row order.
fn group_id(location: &SourceLocation, members: &[ModRepositoryExport]) -> Result<String, String> {
    let source = crate::repository_sources::package_document_path(location)
        .unwrap_or_else(|| location.address());
    let mut identities = members
        .iter()
        .map(|repo| {
            let address = repository_address_key(
                &repo.provider,
                &repo.username,
                &repo.repository,
                repo.region.as_deref(),
            );
            let file = (repo.download_mode == ModDownloadMode::RepositoryFile)
                .then_some((&repo.branch, &repo.file_path));
            serde_json::to_string(&(address, repo.channel, file, &repo.install_target))
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    identities.sort_unstable();
    if identities.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("同组仓库发布坐标重复".into());
    }
    let guid = members[0].plugin_guid.trim().to_ascii_lowercase();
    let digest = Sha256::digest(format!("{source}\0{guid}\0{}", identities.join("\0")));
    Ok(format!("{digest:x}"))
}

pub(super) fn expand(
    entries: Vec<Value>,
    location: &SourceLocation,
) -> Result<Vec<ModRepositoryExport>, String> {
    let mut output = Vec::with_capacity(entries.len());
    // Bound amplification of shared notes/relations in untrusted 1 MiB documents.
    let mut budget = 8 * MAX_SOURCE_BYTES;
    for entry in entries {
        let Value::Table(mut common) = entry else {
            return Err("mods 必须使用数组表".into());
        };
        // Backup fields never allow a source to join another declaration.
        common.remove("repository_group");
        normalize_release_limit(&mut common)?;
        relation_tables::unpack(&mut common, relation_tables::MOD)?;
        let Some(Value::Array(members)) = common.remove("repositories") else {
            output.push(decode(common)?);
            continue;
        };
        if members.is_empty() {
            return Err("mods.repositories 不能为空".into());
        }
        let size = toml::to_string(&common).map_err(|e| e.to_string())?.len();
        budget = budget
            .checked_sub(size.saturating_mul(members.len()))
            .ok_or("展开仓库配置过大")?;
        let plan: NetworkPlanSelection = common
            .remove("network_plan")
            .map(Value::try_into)
            .transpose()
            .map_err(|e: toml::de::Error| e.to_string())?
            .unwrap_or_default();
        let start = output.len();
        for member in members {
            let Value::Table(mut member) = member else {
                return Err("请使用 [[mods.repositories]]".into());
            };
            normalize_release_limit(&mut member)?;
            // Default relations and the full version override list inherit independently.
            relation_tables::unpack(&mut member, relation_tables::MOD)?;
            let mut table = common.clone();
            if !member.contains_key("asset_rules")
                && member.get("download_mode").and_then(Value::as_str) == Some("repository_file")
            {
                table.remove("asset_rules");
            }
            table.extend(member);
            let mut repo = decode(table)?;
            repo.network_plan = repo.network_plan.inherit(&plan);
            output.push(repo);
        }
        let group = group_id(location, &output[start..])?;
        for repo in &mut output[start..] {
            repo.repository_group = Some(group.clone());
        }
    }
    // Legacy duplicate rows keep their old handling. A grouped endpoint may
    // never be overwritten by another declaration with the same identity.
    if output.iter().any(|repo| repo.repository_group.is_some()) {
        let mut seen = HashMap::new();
        for repo in &output {
            let grouped = repo.repository_group.is_some();
            if seen
                .insert(export_key(repo), grouped)
                .is_some_and(|previous| previous || grouped)
            {
                return Err("仓库身份重复，无法确定所属的 mods.repositories".into());
            }
        }
    }
    Ok(output)
}
