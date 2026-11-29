use super::channels::{
    INSTALLER_GITEE_OWNER, INSTALLER_GITEE_REPO, INSTALLER_GITHUB_OWNER, INSTALLER_GITHUB_REPO,
    InstallerRegion,
};
use semver::Version;

pub(crate) const OFFICIAL_WEBSITE: &str = "https://oc2modmanager.ch3ng.top";

pub(crate) fn release_list_url(region: InstallerRegion) -> String {
    match region {
        InstallerRegion::MainlandChina => {
            format!("https://gitee.com/{INSTALLER_GITEE_OWNER}/{INSTALLER_GITEE_REPO}/releases")
        }
        InstallerRegion::International => {
            format!("https://github.com/{INSTALLER_GITHUB_OWNER}/{INSTALLER_GITHUB_REPO}/releases")
        }
    }
}

pub(crate) fn official_release_url(version: &str) -> String {
    let github = release_list_url(InstallerRegion::International);
    match Version::parse(version) {
        Ok(version) if version.pre.is_empty() && version.build.is_empty() => {
            format!("{github}/tag/v{version}")
        }
        _ => github,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_history_only_accepts_canonical_stable_versions() {
        let releases = release_list_url(InstallerRegion::International);
        assert_eq!(
            official_release_url("2.4.8"),
            format!("{releases}/tag/v2.4.8")
        );
        for input in [
            "2.4.8-beta.1",
            "2.4.8+dev",
            "2.4.8/../../other",
            "https://example.org",
        ] {
            assert_eq!(official_release_url(input), releases);
        }
    }
}
