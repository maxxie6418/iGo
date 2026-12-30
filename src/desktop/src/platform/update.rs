//! Check on request. Only install assets bound to the selected version by the
//! release key embedded at build time, after a second explicit user action.
use semver::Version;
use std::cmp::Ordering;

mod download;
#[cfg_attr(windows, path = "update/windows.rs")]
#[cfg_attr(target_os = "macos", path = "update/macos.rs")]
mod native;

const ATOM: &str = "http://www.w3.org/2005/Atom";
const TAG_BASE: &str = "https://github.com/maxxie6418/iGo/releases/tag/";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Empty,
    Current,
    Available(Release),
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    tag: String,
}

impl Release {
    pub fn tag(&self) -> &str {
        &self.tag
    }

    pub fn open(&self) -> Result<(), String> {
        super::web::launch(format!("{TAG_BASE}{}", self.tag))
    }
}

pub fn check() -> Outcome {
    match super::model::release_feed() {
        Ok(data) => parse(&data, env!("CARGO_PKG_VERSION")),
        Err(_) => Outcome::Failed,
    }
}

pub(crate) fn parse(data: &[u8], current: &str) -> Outcome {
    let Ok(current) = Version::parse(current) else {
        return Outcome::Failed;
    };
    let Some(doc) = std::str::from_utf8(data)
        .ok()
        .and_then(|xml| roxmltree::Document::parse(xml).ok())
    else {
        return Outcome::Failed;
    };
    let feed = doc.root_element();
    if !feed.has_tag_name((ATOM, "feed")) {
        return Outcome::Failed;
    }
    let mut has_entries = false;
    let mut has_version = false;
    let mut latest: Option<(Version, &str)> = None;
    for entry in feed.children().filter(|n| n.has_tag_name((ATOM, "entry"))) {
        has_entries = true;
        for link in entry.children().filter(|n| n.has_tag_name((ATOM, "link"))) {
            let Some(tag) = link
                .attribute("href")
                .and_then(|s| s.strip_prefix(TAG_BASE))
            else {
                continue;
            };
            // Only a semantic version may reach the browser. Ignore arbitrary URLs,
            // unrelated tags and version strings in titles or release notes.
            if tag.len() > 100 {
                continue;
            }
            let Ok(version) = Version::parse(tag.strip_prefix('v').unwrap_or(tag)) else {
                continue;
            };
            has_version = true;
            if current.pre.is_empty() && !version.pre.is_empty() {
                continue;
            }
            if latest
                .as_ref()
                .is_none_or(|(v, _)| version.cmp_precedence(v) == Ordering::Greater)
            {
                latest = Some((version, tag));
            }
        }
    }
    match latest {
        Some((v, tag)) if v.cmp_precedence(&current) == Ordering::Greater => {
            Outcome::Available(Release { tag: tag.into() })
        }
        Some(_) => Outcome::Current,
        None if has_entries && !has_version => Outcome::Failed,
        None => Outcome::Empty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(tags: &[&str], current: &str) -> Outcome {
        let mut xml = format!(r#"<feed xmlns="{ATOM}">"#);
        for tag in tags {
            xml.push_str(&format!(
                r#"<entry><link rel="alternate" href="{TAG_BASE}{tag}"/></entry>"#
            ));
        }
        xml.push_str("</feed>");
        parse(xml.as_bytes(), current)
    }

    #[test]
    fn check_versions_and_open_only_the_selected_project_tag() {
        let outcome = feed(&["v1.0.0-dev.10", "1.0.0-dev.3"], "1.0.0-dev.2");
        let Outcome::Available(release) = outcome else {
            panic!("{outcome:?}")
        };
        release.open().unwrap();
        assert_eq!(
            super::super::web::take_test_url(),
            Some(format!("{TAG_BASE}v1.0.0-dev.10"))
        );
        assert_eq!(
            feed(&["v1.0.1-beta.1", "1.0.0+build.2"], "1.0.0"),
            Outcome::Current
        );
        assert_eq!(feed(&["v0.9.1"], "1.0.0"), Outcome::Current);
        assert!(matches!(
            feed(&["v1.0.0"], "1.0.0-dev.2"),
            Outcome::Available(_)
        ));
    }

    #[test]
    fn distinguish_empty_feed_and_unusable_responses() {
        assert_eq!(feed(&[], "1.0.0"), Outcome::Empty);
        assert_eq!(feed(&["v2.0.0-beta.1"], "1.0.0"), Outcome::Empty);
        assert_eq!(parse(b"<html/>", "1.0.0"), Outcome::Failed);
        assert_eq!(feed(&["v9.9.9/other"], "1.0.0-dev.1"), Outcome::Failed);
        let other_project = br#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry><link href="https://example.org/releases/tag/v9.9.9"/></entry>
        </feed>"#;
        assert_eq!(parse(other_project, "1.0.0-dev.1"), Outcome::Failed);
        assert_eq!(parse(other_project, "1.0.0"), Outcome::Failed);
    }

    #[test]
    #[ignore = "explicit live GitHub check"]
    fn live_igo_release_feed() {
        let result = check();
        println!("GitHub Releases: {result:?}");
        assert_ne!(result, Outcome::Failed);
    }
}
