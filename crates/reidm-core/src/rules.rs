//! Rules by site and name: what comes from there, or is called that, goes into this folder, waits in
//! that queue. They are read from the top and the first that fits decides; a download that none fits
//! is sorted by type as ever, and so is one whose rule names neither a folder nor a queue, which
//! makes that rule an exception to those below it.

use crate::{hf, hosts, Request, Settings};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MOST: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// `example.com`, its subdomains included: where the file is, or the page it came from. Empty
    /// for any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// `*S??E??*`, or a word that is anywhere in the name. Empty for any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// Without a folder: into this category's, whatever the file's type and wherever that folder is by then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<u32>,
}

impl Rule {
    /// As it is kept: a pasted address is its site.
    pub(crate) fn tidy(mut self) -> Rule {
        let s = self.site.trim();
        let host = s.contains("://").then(|| hosts::host_of(s)).flatten();
        self.site = host.unwrap_or_else(|| s.split('/').next().unwrap_or("").trim_start_matches("*.").to_ascii_lowercase());
        self.site = self.site.trim_start_matches("www.").to_string();
        self.name = self.name.trim().to_string();
        self.folder = self.folder.filter(|f| !f.as_os_str().is_empty());
        self.category = self.category.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        self
    }

    pub fn fits(&self, url: &str, referer: Option<&str>, name: &str) -> bool {
        let at = |address: &str| {
            let h = hosts::host_of(address).unwrap_or_default().to_ascii_lowercase();
            // A port, which `host_of` keeps when it is unusual, is no part of the site.
            let h = h.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(h.as_str(), |(h, _)| h);
            h == self.site || h.strip_suffix(self.site.as_str()).is_some_and(|h| h.ends_with('.'))
        };
        let site = self.site.is_empty() || at(url) || referer.is_some_and(at);
        let named = match self.name.as_str() {
            "" => true,
            p if p.contains(['*', '?']) => hf::glob(p, name),
            word => name.to_lowercase().contains(&word.to_lowercase()),
        };
        site && named
    }
}

pub(crate) fn validate(rules: &[Rule], queue_there: impl Fn(u32) -> bool, category_there: impl Fn(&str) -> bool) -> Result<()> {
    if rules.len() > MOST {
        bail!("{} rules are more than reIDM keeps ({MOST})", rules.len());
    }
    for (i, r) in rules.iter().map(|r| r.clone().tidy()).enumerate() {
        let n = i + 1;
        if r.site.is_empty() && r.name.is_empty() {
            bail!("rule {n} needs a site or a name to go by");
        }
        if r.site.len() > 253 || r.site.contains(char::is_whitespace) || r.name.chars().count() > 200 {
            bail!("rule {n}: a site is a name such as example.com, and a name pattern at most 200 characters");
        }
        if let Some(f) = r.folder.filter(|f| !f.is_absolute()) {
            bail!("rule {n}: the folder must be a full path, not {}", f.display());
        }
        if let Some(c) = r.category.filter(|c| !category_there(c)) {
            bail!("rule {n} names the category {c}, which isn't there");
        }
        if let Some(q) = r.queue.filter(|q| !queue_there(*q)) {
            bail!("rule {n}: there is no queue {q}");
        }
    }
    Ok(())
}

impl Settings {
    /// The first rule that fits a download of `req` called `name`.
    pub fn rule_for(&self, req: &Request, name: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.fits(&req.url, req.referer.as_deref(), name))
    }

    /// Where a rule sends what fits it; none when that goes by type.
    pub fn folder_by_rule(&self, r: &Rule) -> Option<PathBuf> {
        r.folder.clone().or_else(|| self.kind_named(r.category.as_deref()?).map(|k| self.folder_of(k)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_goes_by_site_and_name() {
        let r = |site: &str, name: &str| Rule { site: site.into(), name: name.into(), ..Default::default() }.tidy();
        let uni = r("https://www.uni.example/courses", "");
        assert_eq!(uni.site, "uni.example");
        assert!(uni.fits("https://files.uni.example:8443/a.pdf", None, "a.pdf"));
        assert!(uni.fits("https://cdn.example/a.pdf", Some("https://uni.example/x"), "a.pdf"), "the page it came from");
        assert!(!uni.fits("https://notuni.example/a.pdf", None, "a.pdf") && !uni.fits("https://uni.example.evil.test/", None, "a"));
        let series = r("", "*S??E??*");
        assert!(series.fits("https://a/", None, "Show.s01e02.mkv") && !series.fits("https://a/", None, "Show.mkv"));
        assert!(r("", "Rechnung").fits("https://a/", None, "2026 rechnung 7.pdf"));
        let both = r("a.test", "*.iso");
        assert!(both.fits("https://a.test/x.iso", None, "x.iso") && !both.fits("https://a.test/x.zip", None, "x.zip") && !both.fits("https://b.test/x.iso", None, "x.iso"));
        assert!(validate(&[r("", "")], |_| true, |_| true).is_err());
        assert!(validate(&[Rule { folder: Some("Films".into()), ..uni.clone() }], |_| true, |_| true).is_err());
        assert!(validate(&[Rule { queue: Some(7), ..uni.clone() }], |q| q == 1, |_| true).is_err());
        let filed = Rule { category: Some(" CAD ".into()), ..uni }.tidy();
        assert!(validate(std::slice::from_ref(&filed), |_| true, |c| c == "CAD").is_ok() && validate(std::slice::from_ref(&filed), |_| true, |_| false).is_err());
        let mut s = Settings::new("dl".into(), 8, 4);
        assert_eq!(s.folder_by_rule(&filed), None, "a category that has gone: by type");
        s.categories = vec![crate::category::OwnCategory { name: "CAD".into(), ..Default::default() }];
        assert_eq!(s.folder_by_rule(&filed), Some(PathBuf::from("dl").join("CAD")));
        assert_eq!(s.folder_by_rule(&Rule { folder: Some("x".into()), ..filed }), Some("x".into()));
    }
}
