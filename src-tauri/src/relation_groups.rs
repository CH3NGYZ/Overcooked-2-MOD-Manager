//! Group invariants shared by the manager and oc2-info. Each call is one rule scope.
use std::collections::{HashMap, HashSet};
use std::fmt;

pub(crate) struct GroupMember<'a> {
    pub group: &'a str,
    pub guid: &'a str,
    pub optional: bool,
    pub install_by_default: bool,
}

#[derive(Debug)]
pub(crate) struct GroupError {
    pub group: String,
    reason: &'static str,
}

impl fmt::Display for GroupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "group `{}`: {}", self.group, self.reason)
    }
}

pub(crate) fn valid_group_name(group: &str) -> bool {
    !group.trim().is_empty() && !group.chars().any(char::is_control)
}

/// Check group invariants after the caller has validated the individual grouped rules.
pub(crate) fn validate<'a>(
    members: impl IntoIterator<Item = GroupMember<'a>>,
) -> Result<(), GroupError> {
    let mut groups = HashMap::new();
    for member in members {
        let group = member.group.trim();
        let (optional, has_default, guids) = groups
            .entry(group)
            .or_insert_with(|| (member.optional, false, HashSet::new()));
        let invalid = |reason| GroupError {
            group: group.to_owned(),
            reason,
        };
        if *optional != member.optional {
            return Err(invalid("同组的 optional 必须一致"));
        }
        if !guids.insert(member.guid.trim().to_ascii_lowercase()) {
            return Err(invalid("同组不能重复声明相同的 guid（忽略大小写）"));
        }
        if *has_default && member.install_by_default {
            return Err(invalid("同组最多只能有一个 install_by_default = true"));
        }
        *has_default |= member.install_by_default;
    }
    Ok(())
}
