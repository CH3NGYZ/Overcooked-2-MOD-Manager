//! Source-independent identity shared by the manager and the author tool.

pub(crate) fn encode(name: &str, name_zh: Option<&str>, author: &str) -> Option<String> {
    if name.trim().is_empty() {
        return None;
    }
    Some(
        [author, name, name_zh.unwrap_or_default()]
            .map(|part| {
                part.trim()
                    .to_ascii_lowercase()
                    .replace('%', "%25")
                    .replace('|', "%7C")
            })
            .join("|"),
    )
}

pub(crate) fn normalize(id: &str) -> Option<String> {
    let mut parts = id.split('|');
    let [author, name, name_zh] = [parts.next()?, parts.next()?, parts.next()?];
    if parts.next().is_some() || id.chars().any(char::is_control) {
        return None;
    }
    // Decode separators before %25, which may precede literal text such as "7C".
    let [author, name, name_zh] = [author, name, name_zh].map(|part| {
        part.replace("%7C", "|")
            .replace("%7c", "|")
            .replace("%25", "%")
    });
    encode(&name, Some(&name_zh), &author)
}
