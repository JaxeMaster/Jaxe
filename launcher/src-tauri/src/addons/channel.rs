//! Selection rules shared by Play and the explicit Kerosene refresh.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Package {
    pub tag: String,
    pub url: String,
    pub sha: String,
}

pub(super) fn version(tag: &str) -> Option<&str> {
    let v = tag.strip_prefix('v')?;
    let (core, suffix) = v.split_once('-').map_or((v, None), |(a, b)| (a, Some(b)));
    if suffix
        .is_some_and(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.'))
    {
        return None;
    }
    let mut parts = core.split('.');
    for _ in 0..3 {
        let p = parts.next()?;
        if p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    parts.next().is_none().then_some(v)
}

pub(super) fn upstream<'a>(
    tag: &str,
    assets: impl Iterator<Item = (&'a str, Option<u64>, Option<&'a str>)>,
) -> Option<Package> {
    let name = format!("Kerosene-{}-larp.zip", version(tag)?);
    let mut found = assets.filter(|a| a.0 == name);
    let (_, id, digest) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let id = id.filter(|id| *id > 0)?;
    let hash = digest?.strip_prefix("sha256:")?;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(Package {
        tag: tag.to_owned(),
        url: format!("https://api.github.com/repos/ACDevkit/Kerosene/releases/assets/{id}"),
        sha: hash.to_ascii_uppercase(),
    })
}

pub(super) fn matches_product(tag: &str, product: &str) -> bool {
    version(tag).is_some_and(|v| v.eq_ignore_ascii_case(product))
}
pub(super) fn refresh(
    upstream: bool,
    force: bool,
    complete: bool,
    current: bool,
    recent: bool,
) -> bool {
    force || !complete || if upstream { !recent } else { !current }
}
pub(super) fn patch_allowed(upstream: bool, tag: &str, stock: &str, patch: &str) -> bool {
    !upstream && matches_product(tag, stock) && matches_product(tag, patch)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_asset_and_digest_are_required() {
        let tag = "v0.15.0-alpha";
        let good = format!("sha256:{}", "de".repeat(32));
        let asset = (
            "Kerosene-0.15.0-alpha-larp.zip",
            Some(492),
            Some(good.as_str()),
        );
        let file = upstream(tag, [asset].into_iter()).unwrap();
        assert_eq!(file.tag, tag);
        assert_eq!(file.sha, "DE".repeat(32));
        assert_eq!(
            file.url,
            "https://api.github.com/repos/ACDevkit/Kerosene/releases/assets/492"
        );
        assert!(upstream(tag, [asset, asset].into_iter()).is_none());
        for bad in [
            ("other.zip", asset.1, asset.2),
            (asset.0, None, asset.2),
            (asset.0, Some(0), asset.2),
            (asset.0, asset.1, Some("sha256:0")),
            (asset.0, asset.1, None),
        ] {
            assert!(upstream(tag, [bad].into_iter()).is_none());
        }
        for bad in [
            "v0",
            "0.15.0",
            "v0.15.0-",
            "v0.15.0.0",
            "v0.15.b",
            "v1.2.3/extra",
        ] {
            assert!(version(bad).is_none());
        }
    }
    #[test]
    fn managed_and_upstream_cache_rules_stay_separate() {
        for channel in [false, true] {
            assert!(refresh(channel, true, true, true, true));
            assert!(refresh(channel, false, false, true, true));
        }
        assert!(refresh(false, false, true, false, true));
        assert!(!refresh(false, false, true, true, false));
        assert!(refresh(true, false, true, true, false));
        assert!(!refresh(true, false, true, false, true));
    }
    #[test]
    fn never_mix_a_rebuild_with_a_different_version_or_channel() {
        assert!(patch_allowed(false, "v1.2.3", "1.2.3", "1.2.3"));
        assert!(!patch_allowed(true, "v1.2.3", "1.2.3", "1.2.3"));
        assert!(!patch_allowed(false, "v1.2.3", "1.2.2", "1.2.3"));
        assert!(!patch_allowed(false, "v1.2.3", "1.2.3", ""));
    }
}
