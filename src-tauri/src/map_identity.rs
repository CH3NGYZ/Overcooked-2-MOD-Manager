//! Local map identity and explicit cross-map relationship IDs.

/// Keep the source spelling; local installation matching is case-insensitive.
pub(crate) fn encode(name: &str, name_zh: Option<&str>, author: &str) -> Option<String> {
    if name.trim().is_empty() {
        return None;
    }
    Some(
        [author, name, name_zh.unwrap_or_default()]
            .map(|part| part.trim().replace('%', "%25").replace('|', "%7C"))
            .join("|"),
    )
}

/// Explicit `mapid` values are opaque strings; matching folds ASCII case only.
pub(crate) fn normalize(id: &str) -> Option<String> {
    let id = id.trim();
    (!id.is_empty() && !id.chars().any(char::is_control)).then(|| id.to_owned())
}

pub(crate) const INVALID_MAP_ID: &str = "mapid 必须是显式分配的非空 ID，不能包含控制字符";
