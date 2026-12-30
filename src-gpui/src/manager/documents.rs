mod media;

pub(super) use media::DocumentFrame;

use super::*;
use gpui_kit::component::text::TextView;
use std::{cmp::Ordering, collections::HashSet, sync::LazyLock};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Language {
    locale: String,
    is_code: bool,
}

static HEADINGS: LazyLock<HashMap<String, Language>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(
        env!("OUT_DIR"),
        "/messages.json.headings"
    )))
    .unwrap()
});

fn heading_key(heading: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfkc()
        .normalize(heading)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// Only top-level headings separate languages. Code fences, block quotes and
// nested lists may contain identical text without starting a new language.
pub(super) fn section<'a>(source: &'a str, locale: &str, package: bool) -> &'a str {
    use ::markdown::{ParseOptions, mdast::Node, to_mdast};
    let Ok(tree) = to_mdast(source, &ParseOptions::default()) else {
        return source;
    };
    let headings = tree
        .children()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let Node::Heading(heading) = node else {
                return None;
            };
            let position = node.position()?;
            Some((
                heading.depth,
                HEADINGS.get(&heading_key(&node.to_string())),
                position.start.offset,
                position.end.offset,
            ))
        })
        .collect::<Vec<_>>();
    for depth in 1..=if package { 2 } else { 1 } {
        let mut found = false;
        let mut fallback = None;
        for (index, &(level, language, _, end)) in headings.iter().enumerate() {
            let Some(language) = language.filter(|_| level == depth) else {
                continue;
            };
            found = true;
            if language.locale != locale {
                continue;
            }
            let next = headings[index + 1..]
                .iter()
                .find(|h| h.0 <= depth)
                .map_or(source.len(), |h| h.2);
            let Some(body) = source
                .get(end..next)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !package || !language.is_code {
                return body;
            }
            fallback.get_or_insert(body);
        }
        if found {
            return fallback.unwrap_or(if package { source } else { "" });
        }
    }
    source
}

/// Keep inline text together, but separate paragraphs, list items and hard
/// breaks. A card wraps one paragraph, while its drawer renders the original.
pub(super) fn summary(source: &str) -> String {
    use ::markdown::{ParseOptions, mdast::Node, to_mdast};

    fn collect(node: &Node, out: &mut String) {
        match node {
            Node::Text(text) => out.push_str(&text.value),
            Node::InlineCode(code) => out.push_str(&code.value),
            Node::Code(code) => out.push_str(&code.value),
            _ => {
                for child in node.children().into_iter().flatten() {
                    collect(child, out);
                }
            }
        }
        if matches!(
            node,
            Node::Paragraph(_)
                | Node::Heading(_)
                | Node::Break(_)
                | Node::Code(_)
                | Node::TableCell(_)
        ) {
            out.push(' ');
        }
    }

    let mut plain = String::new();
    match to_mdast(source, &ParseOptions::gfm()) {
        Ok(tree) => collect(&tree, &mut plain),
        Err(_) => plain.push_str(source),
    }
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn web_link(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "https" | "http")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn release_history<'a>(
    repo: &'a Value,
    target: &'a Value,
    installed: &str,
    map: bool,
    compare: crate::ReleaseOrder,
) -> Vec<&'a Value> {
    if yes(&target["draft"]) {
        return vec![];
    }
    let selected = text(&target["tag_name"]);
    let table = list(&repo["asset_versions"]);
    let order = |a: &str, b: &str| {
        if !map || table.is_empty() {
            return compare(a, b);
        }
        let position = |tag: &str| {
            table
                .iter()
                .position(|row| row["mapset_version"] == tag)
                .or_else(|| {
                    table.iter().position(|row| {
                        compare(text(&row["mapset_version"]), tag) == Some(Ordering::Equal)
                    })
                })
        };
        Some(position(a)?.cmp(&position(b)?))
    };
    let releases = list(&repo["cached_releases"]);
    if installed.is_empty()
        || order(selected, installed) != Some(Ordering::Greater)
        || (map
            && (yes(&repo["shared_release_notes"])
                || (table.is_empty() && !releases.iter().any(|row| row["tag_name"] == installed))))
    {
        return vec![target];
    }
    let mut seen = HashSet::from([selected]);
    let mut history = releases
        .iter()
        .filter(|row| {
            let tag = text(&row["tag_name"]);
            !yes(&row["draft"])
                && !text(&row["body"]).trim().is_empty()
                && order(tag, installed) == Some(Ordering::Greater)
                && order(tag, selected) == Some(Ordering::Less)
                && seen.insert(tag)
        })
        .collect::<Vec<_>>();
    history.sort_by(|a, b| {
        order(text(&a["tag_name"]), text(&b["tag_name"])).unwrap_or(Ordering::Equal)
    });
    if history.windows(2).any(|pair| {
        !matches!(
            order(text(&pair[0]["tag_name"]), text(&pair[1]["tag_name"])),
            Some(Ordering::Less | Ordering::Equal)
        )
    }) {
        return vec![target];
    }
    history.push(target);
    history
}

impl Manager {
    pub(super) fn document(
        &self,
        id: impl Into<ElementId>,
        source: &str,
        cx: &Cx,
    ) -> Stateful<Div> {
        self.document_frame(id, source, None, cx)
    }

    pub(super) fn document_frame(
        &self,
        id: impl Into<ElementId>,
        source: &str,
        frame: Option<&DocumentFrame>,
        cx: &Cx,
    ) -> Stateful<Div> {
        div().id(id).w_full().child(media::Reader {
            manager: cx.weak_entity(),
            source: source.to_owned(),
            dark: self.dark,
            frame: frame.cloned(),
        })
    }

    pub(super) fn package_notes(&self, repo: &Value, target: &Value, map: bool) -> String {
        let id = text(&repo["id"]);
        let installed = if map {
            let mut sets = list(self.data("get_level_sets")).iter().filter(|set| {
                set["error"].is_null() && !yes(&set["local_import"]) && set["map_id"] == id
            });
            match (sets.next(), sets.next()) {
                (Some(set), None) => text(&set["installed_mapset_version"]),
                _ => "",
            }
        } else {
            let mut items = list(&self.data("get_local_mods")["mods"])
                .iter()
                .filter(|item| {
                    catalog::mod_matches(item, repo)
                        && (item["repository_binding"].is_null()
                            || (catalog::binding_matches(&item["repository_binding"], repo)
                                && (repo["channel"] == "all"
                                    || repo["channel"] == item["repository_binding"]["channel"])))
                        && !yes(&item["is_dependency"])
                        && !yes(&item["release_companion"])
                        && !yes(&item["duplicate_cleanup_available"])
                        && !matches!(
                            text(&item["status"]),
                            "duplicate_lower_version" | "not_release_asset"
                        )
                });
            match (items.next(), items.next()) {
                (Some(item), None) => {
                    let local = item["update_version"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| text(&item["version"]))
                        .trim();
                    let tag = text(&item["repository_binding"]["tag"]).trim();
                    if (self.release_order)(tag, local) == Some(Ordering::Equal) {
                        tag
                    } else {
                        local
                    }
                }
                _ => "",
            }
        };
        let mut sections = vec![self.localized(repo, "note")];
        for entry in release_history(repo, target, installed, map, self.release_order) {
            let notes = section(text(&entry["body"]), &self.prefs.locale, true);
            let tag = text(&entry["tag_name"]);
            let prerelease = if yes(&entry["prerelease"]) {
                self.tr("modsLocal.preReleaseVersion")
            } else {
                String::new()
            };
            let published = chrono::DateTime::parse_from_rfc3339(text(&entry["published_at"]))
                .map(|time| time.to_utc().format("%Y-%m-%d %H:%M UTC").to_string())
                .unwrap_or_default();
            sections.push(format!("### {tag}  {prerelease}\n\n{published}\n\n{notes}"));
        }
        sections.join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::{json, release_history, section, summary, web_link};

    #[test]
    fn card_summary_keeps_readable_text_without_markdown_or_hard_breaks() {
        let source = "### 记菜器\r\n\r\n**注意事项**：\n- 按 `F6`  打开[菜单](https://example.invalid)\n- 下一行  \n  更多\n\n![图片](image.png)";
        assert_eq!(
            summary(source),
            "记菜器 注意事项： 按 F6 打开菜单 下一行 更多"
        );
        assert!(summary("\n  \r\n").is_empty());
    }

    #[test]
    fn language_sections_ignore_fences_and_respect_heading_depth() {
        let source = "## en\nenglish\n## 简体中文\n配方\n~~~\n## en\n~~~\n# End\ncommon";
        assert_eq!(section(source, "zh-CN", true), "配方\n~~~\n## en\n~~~");
        assert_eq!(section(source, "en", true), "english");
        assert_eq!(section("# Ｅｎｇｌｉｓｈ\nwidth", "en", true), "width");
        assert_eq!(section(source, "fr", true), source);
        assert_eq!(section("# ja\n変更点", "de", false), "");
        assert_eq!(section("# en\ncode\n# English\nvalue", "en", true), "value");
    }

    #[test]
    fn renderer_never_opens_an_embedded_command_or_file() {
        for invalid in [
            "file:///tmp/secret",
            "javascript:alert(1)",
            "https://user:pass@host",
            "data:,x",
            "../readme",
        ] {
            assert!(!web_link(invalid));
        }
        assert!(web_link("https://example.com/project"));
    }

    #[test]
    fn upgrade_review_follows_package_order_and_keeps_the_target() {
        let repo = json!({"asset_versions":[{"mapset_version":"1"},{"mapset_version":"1-fix"},{"mapset_version":"2"}],
            "cached_releases":[{"tag_name":"1-fix","body":"fix"},{"tag_name":"1-fix","body":"repeat"},{"tag_name":"3","body":"future"}]});
        let target = json!({"tag_name":"2"});
        let notes = release_history(&repo, &target, "1", true, |a, b| Some(a.cmp(b)));
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0]["body"], "fix");
        assert_eq!(notes[1]["tag_name"], "2");
    }
}
