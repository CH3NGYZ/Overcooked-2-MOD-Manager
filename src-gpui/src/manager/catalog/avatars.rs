use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashSet;

#[derive(Default)]
pub(in crate::manager) struct Avatars {
    requested: HashSet<String>,
    images: HashMap<String, Arc<Image>>,
}

fn key(item: &Value) -> Option<String> {
    let owner = text(&item["username"]).trim();
    let provider = text(&item["provider"]);
    if owner.is_empty()
        || !matches!(provider, "github" | "gitcode" | "gitee")
        || text(&item["source_id"]).starts_with("dev-local-")
    {
        return None;
    }
    Some(format!("{provider}:{}", owner.to_lowercase()))
}

fn decode(url: &str) -> Option<Arc<Image>> {
    let (mime, content) = url.strip_prefix("data:image/")?.split_once(";base64,")?;
    let format = match mime {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(
        format,
        STANDARD.decode(content).ok()?,
    )))
}

impl Manager {
    pub(super) fn avatar(&self, item: &Value) -> Option<Arc<Image>> {
        self.avatars.images.get(&key(item)?).cloned()
    }

    pub(in crate::manager) fn load_avatars(&mut self) {
        if self.updates.locked || self.onboarding.playing || self.busy("get_repository_avatars") {
            return;
        }
        let items = match self.page {
            Page::OnlineMods => list(&self.data("config")["repositories"]),
            Page::OnlineMaps => list(self.data("get_maps")),
            _ => return,
        };
        // Limit each reply, including when the catalog has hundreds of owners.
        let mut seen = HashSet::new();
        let owners = items
            .iter()
            .filter_map(|repo| {
                let id = key(repo)?;
                if self.avatars.requested.contains(&id) || !seen.insert(id) {
                    return None;
                }
                Some(json!({"owner":text(&repo["username"]).trim(),"provider":repo["provider"]}))
            })
            .take(20)
            .collect::<Vec<_>>();
        if owners.is_empty() {
            return;
        }
        self.avatars.requested.extend(seen);
        self.call_result(
            "get_repository_avatars",
            json!({"owners":owners}),
            |ui, result, _, _| {
                if let Ok(Value::Object(values)) = result {
                    for (key, value) in values {
                        if let Some(image) = decode(text(&value)) {
                            ui.avatars.images.insert(key, image);
                        }
                    }
                }
                ui.load_avatars();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, json, key};
    #[test]
    fn provider_scopes_owner_names_and_offline_sources_are_skipped() {
        let item = json!({"provider":"github","username":"  Test "});
        assert_eq!(key(&item).as_deref(), Some("github:test"));
        assert_ne!(
            key(&item),
            key(&json!({"provider":"gitee","username":"Test"}))
        );
        assert!(
            key(&json!({"provider":"github","username":"Test","source_id":"dev-local-repo"}))
                .is_none()
        );
        assert!(decode("file:///local").is_none());
    }
}
