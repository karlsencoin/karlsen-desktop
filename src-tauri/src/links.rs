//! Web pages Desktop opens in the system browser. Everything else is refused, so a script in the
//! window can not hand data to other sites this way.

use tauri::Url;

/// Karlsen sites: any page.
const OWN_HOSTS: [&str; 6] = [
    "karlsencoin.org",
    "explorer.karlsencoin.org",
    "kgi.karlsencoin.org",
    "wallet.karlsencoin.org",
    "ai.karlsencoin.org",
    "x.karlsencoin.org",
];

/// Exactly these pages of other sites.
const PAGES: [&str; 4] =
    ["https://github.com/karlsencoin", "https://discord.gg/QyrvshRBJV", "https://t.me/KarlsenCoin", "https://phantom.app/"];

pub fn is_allowed(url: &str) -> bool {
    if PAGES.contains(&url) {
        return true;
    }
    let Ok(u) = Url::parse(url) else { return false };
    if u.scheme() != "https" || u.port().is_some() || !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    match u.host_str() {
        Some(host) if OWN_HOSTS.contains(&host) => true,
        Some("github.com") => {
            u.path().starts_with("/karlsencoin/karlsen-desktop/releases") && u.query().is_none() && !u.path().contains("..")
        }
        Some("explorer.solana.com") => u.query().is_none() && is_solana_page(u.path()),
        _ => false,
    }
}

/// "/tx/<signature>" or "/address/<address>"
fn is_solana_page(path: &str) -> bool {
    let id = path.strip_prefix("/tx/").or_else(|| path.strip_prefix("/address/"));
    id.is_some_and(|id| (32..=88).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::is_allowed;

    #[test]
    fn known_pages_only() {
        for ok in [
            "https://explorer.karlsencoin.org/blocks/abc",
            "https://wallet.karlsencoin.org/?open=bridge",
            "https://x.karlsencoin.org/",
            "https://github.com/karlsencoin",
            "https://github.com/karlsencoin/karlsen-desktop/releases/tag/v3.1.0",
            "https://discord.gg/QyrvshRBJV",
            "https://explorer.solana.com/tx/qMQQLMFAUiQ4qkGZLyJFiBtkGKbcivpPxraTKcuRbBZJEtqwiSDPHL7ax4dqKyFuNTnQzDACmdvVf6Z6r9HTVnR",
        ] {
            assert!(is_allowed(ok), "{ok}");
        }
        for bad in [
            "http://karlsencoin.org/",
            "https://karlsencoin.org.example.com/",
            "https://example.com/?x=https://karlsencoin.org/",
            "https://user@karlsencoin.org/",
            "https://karlsencoin.org:8443/",
            "https://github.com/someone/repo",
            "https://github.com/karlsencoin/karlsen-desktop/releases/../../../x",
            "https://explorer.solana.com/tx/abc?x=1",
            "https://t.me/other",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "",
        ] {
            assert!(!is_allowed(bad), "{bad}");
        }
    }
}
