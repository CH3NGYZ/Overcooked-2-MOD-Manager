//! A denied write can need a new grant or simply a wait. Preserve the
//! current draft in both cases, but never change its target on a retry.
use super::*;
use chrono::{DateTime, Local};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Issue {
    Permission(String),
    RateLimited(Option<i64>),
}

impl Issue {
    pub(super) fn parse(message: &str) -> Option<Self> {
        let (tag, query) = message
            .trim()
            .split_once('?')
            .unwrap_or((message.trim(), ""));
        let parameter = |name: &str| {
            url::form_urlencoded::parse(query.as_bytes())
                .find_map(|(key, value)| (key == name).then(|| value.into_owned()))
        };
        match tag {
            "mapPublish.missingPermission" => parameter("permission")
                .filter(|p| !p.is_empty())
                .map(Self::Permission),
            "mapPublish.rateLimited" => Some(Self::RateLimited(
                parameter("reset").and_then(|s| s.parse().ok()),
            )),
            _ => None,
        }
    }
}

impl Publisher {
    fn owns_request(&self, command: &str, request: &Value) -> bool {
        if request["provider"] != self.provider()
            || request["owner"] != self.repo["owner"]
            || request["repository"] != self.repo["name"]
            || !yes(&self.repo["push"])
        {
            return false;
        }
        match command {
            "delete_publish_release" => {
                !self.gitcode
                    && self
                        .releases
                        .iter()
                        .any(|r| r["tag"] == request["tag"] && r["id"] == request["release_id"])
            }
            "delete_publish_asset" => self.releases.iter().any(|r| {
                r["tag"] == request["tag"]
                    && list(&r["assets"])
                        .iter()
                        .any(|a| a["id"] == request["asset_id"])
            }),
            "save_publish_release" | "upload_publish_asset" => true,
            _ => false,
        }
    }
}

impl Manager {
    pub(super) fn publish_write(
        &mut self,
        command: &'static str,
        args: Value,
        success: impl FnOnce(&mut Self, Value) + 'static,
    ) {
        let revision = self.publish.generation;
        let coords = self.publish.coordinates();
        let request = args.get("request").unwrap_or(&args);
        if self.applying()
            || !self.same_publisher(revision, &coords)
            || !self.publish.owns_request(command, request)
        {
            self.report("modChanges.targetChanged", true);
            return;
        }
        self.call_result(command, args, move |ui, result, _, _| {
            if !ui.same_publisher(revision, &coords) {
                return;
            }
            match result {
                Ok(value) => {
                    ui.publish.issue = None;
                    success(ui, value);
                }
                Err(tag) => {
                    ui.publish.issue = Issue::parse(&tag);
                    ui.report(&tag, true);
                    // The release may already exist even if its attachment failed.
                    if command == "upload_publish_asset" {
                        ui.publish_releases();
                    }
                }
            }
        });
    }

    pub(super) fn publish_help(&self, issue: &Issue, cx: &Cx) -> Div {
        let mut card = self.card().border_color(rgb(self.palette().accent));
        let permission = match issue {
            Issue::RateLimited(seconds) => {
                let reset = seconds
                    .and_then(|v| DateTime::from_timestamp(v, 0))
                    .map(|dt| dt.with_timezone(&Local).format("%H:%M:%S").to_string())
                    .unwrap_or_else(|| self.tr("mapPublish.rateLimitedUnknown"));
                let hint = self
                    .tr("mapPublish.rateLimitedHint")
                    .replace("{reset}", &reset);
                return card.child(self.sub(&hint));
            }
            Issue::Permission(permission) => permission,
        };
        let mut row = self.row();
        if self.publish.gitcode {
            card = card.child(self.sub("mapPublish.gitcodePermissionHint"));
        } else {
            let scope = permission.to_lowercase();
            let title = if scope.contains("contents") {
                "mapPublish.permissionScopeContents"
            } else if scope.contains("administration") {
                "mapPublish.permissionScopeAdministration"
            } else if scope.contains("metadata") {
                "mapPublish.permissionScopeMetadata"
            } else {
                "mapPublish.permissionScopeOther"
            };
            let label = self.tr(title).replace("{permission}", permission);
            let hint = self
                .tr("mapPublish.permissionHint")
                .replace("{permission}", &label);
            card = card
                .child(self.heading("mapPublish.permissionTitle"))
                .child(self.sub(&hint))
                .child(self.sub("mapPublish.permissionStep1"))
                .child(self.sub("mapPublish.permissionStep2"))
                .child(self.sub("mapPublish.permissionStep3"));
            if let Some(url) = self.publish.auth["install_url"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                let url = url.to_owned();
                row = row.child(
                    self.button("mapPublish.manageAppInstall", cx, move |ui, _, _| {
                        ui.open_release_link(&url)
                    }),
                );
            }
        }
        card.child(row.child(self.button("mapPublish.reauthorize", cx, |ui, _, _| ui.login(true))))
    }
}

#[cfg(test)]
mod tests {
    use super::Issue;
    #[test]
    fn classifies_write_denials_without_guessing_a_missing_permission() {
        assert_eq!(
            Issue::parse("mapPublish.missingPermission?permission=contents%3Dwrite"),
            Some(Issue::Permission("contents=write".into()))
        );
        assert_eq!(
            Issue::parse("mapPublish.rateLimited?reset=1762264817"),
            Some(Issue::RateLimited(Some(1762264817)))
        );
        assert_eq!(
            Issue::parse("mapPublish.rateLimited?reset="),
            Some(Issue::RateLimited(None))
        );
        assert_eq!(Issue::parse("mapPublish.missingPermission"), None);
        assert_eq!(Issue::parse("mapPublish.denied"), None);
    }
}
