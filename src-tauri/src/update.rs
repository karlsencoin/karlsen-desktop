//! Asks GitHub whether a newer release exists. Nothing is downloaded or installed.

use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/karlsencoin/karlsen-desktop/releases/latest";

/// Version of the latest published release if it is newer than this one. Blocking.
pub fn newer_version() -> anyhow::Result<Option<String>> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .https_only(true)
            .user_agent(concat!("karlsen-desktop/", env!("CARGO_PKG_VERSION")))
            .build(),
    );
    let body = agent.get(LATEST).call()?.body_mut().with_config().limit(1024 * 1024).read_to_string()?;
    let release: serde_json::Value = serde_json::from_str(&body)?;
    let tag = release["tag_name"].as_str().unwrap_or_default();
    Ok(is_newer(tag, env!("CARGO_PKG_VERSION")).then(|| tag.trim_start_matches('v').to_string()))
}

fn parse(v: &str) -> Option<[u32; 3]> {
    let mut it = v.trim_start_matches('v').split('.').map(|p| p.parse::<u32>());
    let v = [it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?];
    it.next().is_none().then_some(v)
}

/// Only plain "1.2.3" versions count, so a pre-release or an odd tag is never announced.
fn is_newer(tag: &str, current: &str) -> bool {
    matches!((parse(tag), parse(current)), (Some(t), Some(c)) if t > c)
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v3.1.1", "3.1.0") && is_newer("v3.10.0", "3.9.9") && is_newer("4.0.0", "3.1.0"));
        for t in ["v3.1.0", "v3.0.9", "v3.2.0-rc1", "v3.2", "latest", "", "v3.2.0.1"] {
            assert!(!is_newer(t, "3.1.0"), "{t}");
        }
    }
}
