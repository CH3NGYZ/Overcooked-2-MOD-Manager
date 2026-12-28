use std::{
    collections::{BTreeMap, HashMap},
    sync::LazyLock,
};

pub static LABELS: LazyLock<BTreeMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../src/locale/labels.json")).unwrap());

type Messages = HashMap<String, HashMap<String, String>>;

static CATALOG: LazyLock<Messages> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/messages.json"))).unwrap()
});

fn lookup(locale: &str, key: &str) -> Option<&'static str> {
    let find = |key: &str| {
        CATALOG
            .get(locale)
            .and_then(|table| table.get(key))
            .or_else(|| CATALOG["zh-CN"].get(key))
            .map(String::as_str)
    };
    find(key).or_else(|| key.strip_prefix("error.").and_then(find))
}

fn decode(raw: &str) -> String {
    // The host uses percent-encoded components. '+' is a literal byte, not a
    // space, and a malformed escape leaves the entire parameter unchanged.
    let bytes = raw.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'%'
            && !bytes
                .get(index + 1..index + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            return raw.into();
        }
    }
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw.into())
}

fn reserved(key: &str) -> bool {
    static DOMAINS: LazyLock<std::collections::HashSet<&str>> = LazyLock::new(|| {
        CATALOG["zh-CN"]
            .keys()
            .filter_map(|key| key.split_once('.').map(|(domain, _)| domain))
            .collect()
    });
    let Some((domain, _)) = key.split_once('.') else {
        return false;
    };
    DOMAINS.contains(domain)
        && key.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && part.as_bytes().iter().all(u8::is_ascii_alphanumeric)
        })
        && !matches!(
            key.rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "toml"
                | "json"
                | "log"
                | "exe"
                | "dll"
                | "md"
                | "zip"
                | "png"
                | "jpg"
                | "jpeg"
                | "lock"
                | "txt"
                | "nsh"
                | "wxs"
                | "nsi"
                | "dylib"
                | "cfg"
                | "sig"
                | "db"
                | "app"
                | "rs"
                | "ts"
                | "js"
                | "vue"
        )
}

// Match the inline and legacy protocols in src/locale/backend.ts. Only a
// reason can be another message. Interpolation never reinterprets a path,
// package name, or braces in a user-supplied value as template syntax.
fn render(
    locale: &str,
    input: &str,
    depth: u8,
    backend: bool,
    mut paths: Option<&mut Vec<String>>,
) -> String {
    if depth > 12 {
        return input.into();
    }
    let raw = input.trim_start();
    let key = raw.split(['?', ':', '：']).next().unwrap_or_default();
    let template = lookup(locale, key);
    if template.is_none() && !(backend && reserved(key)) {
        if backend {
            static CONTEXT: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new(r":[ \t]+|：[ \t]*|\r?\n").unwrap());
            if let Some(boundary) = CONTEXT.find(input) {
                let (prefix, tail) = input.split_at(boundary.end());
                return format!("{prefix}{}", render(locale, tail, depth + 1, true, paths));
            }
        }
        return input.into();
    }
    let tail = &raw[key.len()..];
    let mut params = Vec::new();
    if let Some(query) = tail.strip_prefix('?') {
        for part in query.split('&') {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            if name.is_empty() {
                continue;
            }
            params.push((decode(name), decode(value)));
        }
    } else if let Some(reason) = tail.strip_prefix([':', '：']) {
        params.push(("reason".into(), reason.trim_start().into()));
    }
    for (name, value) in &mut params {
        if name == "reason" {
            *value = render(locale, value, depth + 1, true, paths.as_deref_mut());
        } else if let Some(paths) = paths.as_deref_mut()
            && matches!(
                name.as_str(),
                "path" | "paths" | "manifests" | "from_path" | "target_path"
            )
        {
            paths.extend(
                value
                    .lines()
                    .filter(|path| !path.is_empty())
                    .map(str::to_owned),
            );
            *value = lookup(locale, "modChanges.category.file")
                .unwrap_or_default()
                .into();
        }
    }
    let Some(mut template) = template else {
        let fallback = lookup(locale, "error.backendMessageUnknown").unwrap_or(key);
        let detail = params
            .iter()
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        return if detail.is_empty() {
            fallback.into()
        } else {
            format!("{fallback}: {detail}")
        };
    };
    if paths.is_some()
        && let Some((before, last)) = template.rsplit_once('\n')
    {
        if matches!(last, "{paths}" | "{manifests}") {
            template = before
                .rsplit_once('\n')
                .map_or(before, |(summary, _)| summary);
        } else if last.ends_with("{path}") {
            template = before;
        }
    }
    if params.is_empty() {
        return template.into();
    }
    static SLOT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\{([a-zA-Z0-9_]+)\}").unwrap());
    let mut rendered = SLOT
        .replace_all(template, |caps: &regex::Captures| {
            params
                .iter()
                .rev()
                .find(|(k, _)| k == &caps[1])
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| caps[0].to_owned())
        })
        .into_owned();
    if let Some((_, reason)) = params.iter().rev().find(|(k, _)| k == "reason")
        && !reason.is_empty()
        && !rendered.contains(reason)
    {
        rendered.push_str(": ");
        rendered.push_str(reason);
    }
    rendered
}

pub fn translate(locale: &str, tag: &str) -> String {
    if let Some(value) = lookup(locale, tag) {
        return value.into();
    }
    if !tag.contains(['?', ':', '：']) {
        return tag.into();
    }
    render(locale, tag, 0, false, None)
}

pub fn backend_message(locale: &str, message: &str) -> String {
    render(locale, message, 0, true, None)
}

/// The transaction dialog discloses structured file locations separately.
pub(crate) fn change_diagnostic(locale: &str, message: &str) -> (String, Vec<String>) {
    let mut paths = Vec::new();
    let summary = render(locale, message, 0, true, Some(&mut paths));
    (summary, paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_reasons_keep_paths_and_special_characters_literal_in_each_language() {
        for locale in LABELS.keys() {
            let reason = translate(locale, "game.notFound");
            let message = backend_message(
                locale,
                "MOD: modChanges.verifyInstallTarget?path=game.notFound%2B%7Breason%7D&reason=error.game.notFound",
            );
            assert!(message.contains(&reason));
            assert!(message.contains("game.notFound+{reason}"));
            assert!(message.starts_with("MOD: "));
            let os = "C:\\config.toml?first=a=b+100%";
            let expected = translate(locale, "config.writeFailedReason").replace("{reason}", os);
            assert_eq!(
                backend_message(locale, &format!("config.writeFailedReason：{os}")),
                expected
            );
            assert_eq!(
                backend_message(locale, &format!("config.writeFailedReason?reason={os}")),
                expected
            );
        }
    }

    #[test]
    fn unknown_backend_errors_preserve_details_and_filenames() {
        for label in [
            "config.toml",
            "source.json",
            "game.dll",
            "Some: user.package",
            "C:\\config.writeFailedReason",
        ] {
            assert_eq!(backend_message("en", label), label);
        }
        let fallback = translate("en", "error.backendMessageUnknown");
        assert_eq!(
            backend_message("en", "config.futureFailure?reason=a+b=c"),
            format!("{fallback}: a+b=c")
        );
        assert_eq!(
            backend_message("en", "download.cancelled: native detail"),
            format!("{}: native detail", translate("en", "download.cancelled"))
        );
    }

    #[test]
    fn all_languages_have_navigation_and_decode_parameters() {
        assert_eq!(LABELS.len(), 12);
        for language in LABELS.keys() {
            assert!(CATALOG[language].contains_key("nav.overview"));
            assert!(translate(language, "overview.installedCount?count=1%262").contains("1&2"));
        }
        assert_eq!(translate("en", "Untranslated?x=a"), "Untranslated?x=a");
    }
}
