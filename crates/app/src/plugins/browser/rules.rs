//! Content blocker rules (WebKit's `WKContentRuleList` JSON format), compiled once by WebKit and
//! cached in its rule store under an identifier that changes with the rules.

/// Ad and tracker hosts (Peter Lowe's list, one domain per line).
const AD_HOSTS: &str = include_str!("../../../assets/browser/adblock-hosts.txt");

/// Ad containers hidden on every page (conservative: only selectors that are always ads).
const HIDE: &[&str] = &[
    "ins.adsbygoogle",
    ".adsbygoogle",
    "[id^=\"google_ads_iframe\"]",
    "[id^=\"div-gpt-ad\"]",
    "[data-google-query-id]",
    "iframe[src*=\"doubleclick.net\"]",
    "iframe[src*=\"googlesyndication.com\"]",
    "[id^=\"taboola-\"]",
    ".trc_rbox_container",
    ".OUTBRAIN",
    "[data-ad-slot]",
    "amp-ad",
    "amp-embed[type=\"taboola\"]",
];

/// Blocks `domain` and its subdomains when another site loads them (the site's own pages,
/// e.g. visiting doubleclick.net itself, still work).
fn host_rule(domain: &str) -> String {
    let escaped = domain.replace('.', "\\\\.");
    format!(r#"{{"trigger":{{"url-filter":"^https?://([^/:]+\\.)?{escaped}[/:]","load-type":["third-party"]}},"action":{{"type":"block"}}}}"#)
}

/// Rule list blocking ad / tracker requests and hiding common ad slots.
pub fn ads_json() -> String {
    let mut rules: Vec<String> = AD_HOSTS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .map(host_rule)
        .collect();
    let selector = HIDE.iter().map(|s| s.replace('"', "\\\"")).collect::<Vec<_>>().join(", ");
    rules.push(format!(r#"{{"trigger":{{"url-filter":".*"}},"action":{{"type":"css-display-none","selector":"{selector}"}}}}"#));
    format!("[{}]", rules.join(","))
}

/// Rule list that strips cookies from third-party requests.
pub fn third_party_cookies_json() -> String {
    r#"[{"trigger":{"url-filter":".*","load-type":["third-party"]},"action":{"type":"block-cookies"}}]"#.to_string()
}

/// Identifier for a rule list: name plus a hash of its JSON (new rules → new compile).
pub fn identifier(name: &str, json: &str) -> String {
    let h = sha1_smol::Sha1::from(json).digest().to_string();
    format!("fragua-{name}-{}", &h[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_lists_are_valid_json() {
        let ads: serde_json::Value = serde_json::from_str(&ads_json()).expect("ads json");
        let n = ads.as_array().unwrap().len();
        assert!(n > 1000, "{n} rules");
        let first = &ads[0]["trigger"]["url-filter"];
        assert!(first.as_str().unwrap().starts_with("^https?://([^/:]+\\.)?"), "{first}");
        let c: serde_json::Value = serde_json::from_str(&third_party_cookies_json()).unwrap();
        assert_eq!(c[0]["action"]["type"], "block-cookies");
        assert_ne!(identifier("ads", "a"), identifier("ads", "b"));
    }
}
