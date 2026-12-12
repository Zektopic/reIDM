//! The window in other languages. A string the window shows goes through [`tr`], which gives its
//! translation in the language chosen (View › Language, or the system's), or the English when
//! there is none. Catalogs are JSON files beside the source (`i18n/<code>.json`, English → the
//! language), built into the program; a test keeps every catalog in step with the strings the
//! source asks for.
//!
//! Arabic and Persian are left out: egui doesn't shape Arabic script or lay text out right to
//! left, so they would show as disconnected letters in the wrong order.

use std::collections::HashMap;
use std::sync::RwLock;

/// The languages offered: code and the name in that language.
pub const LANGUAGES: [(&str, &str); 13] = [
    ("en", "English"),
    ("cs", "Čeština"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("id", "Bahasa Indonesia"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("pt-BR", "Português (Brasil)"),
    ("ru", "Русский"),
    ("tr", "Türkçe"),
    ("vi", "Tiếng Việt"),
    ("zh-CN", "简体中文"),
];

/// Each catalog, built in.
fn catalog(code: &str) -> Option<&'static str> {
    Some(match code {
        "cs" => include_str!("../i18n/cs.json"),
        "de" => include_str!("../i18n/de.json"),
        "es" => include_str!("../i18n/es.json"),
        "fr" => include_str!("../i18n/fr.json"),
        "id" => include_str!("../i18n/id.json"),
        "it" => include_str!("../i18n/it.json"),
        "ja" => include_str!("../i18n/ja.json"),
        "pt-BR" => include_str!("../i18n/pt-BR.json"),
        "ru" => include_str!("../i18n/ru.json"),
        "tr" => include_str!("../i18n/tr.json"),
        "vi" => include_str!("../i18n/vi.json"),
        "zh-CN" => include_str!("../i18n/zh-CN.json"),
        _ => return None,
    })
}

struct Current {
    map: HashMap<String, &'static str>,
}

static CURRENT: RwLock<Option<Current>> = RwLock::new(None);

/// `de_DE.UTF-8`, `pt-BR`, `zh_Hans_CN`, `zh-TW` → the language offered for it, if any.
pub fn match_language(tag: &str) -> Option<&'static str> {
    let t = tag.split(['.', '@']).next().unwrap_or("").replace('_', "-").to_ascii_lowercase();
    if t.is_empty() || t == "c" || t == "posix" {
        return None;
    }
    let primary = t.split('-').next().unwrap_or("");
    match primary {
        // Simplified Chinese only: Traditional is another catalog.
        "zh" if t.contains("tw") || t.contains("hk") || t.contains("hant") => None,
        "zh" => Some("zh-CN"),
        "pt" => Some("pt-BR"),
        p => LANGUAGES.iter().find(|(c, _)| *c == p).map(|(c, _)| *c),
    }
}

/// The system's language, if it is one offered.
pub fn system_language() -> Option<&'static str> {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Some(l) = std::env::var(var).ok().filter(|v| !v.is_empty()) {
            // LANGUAGE may list several, `de:en`.
            if let Some(m) = l.split(':').find_map(match_language) {
                return Some(m);
            }
            if var != "LANGUAGE" {
                return None;
            }
        }
    }
    #[cfg(windows)]
    {
        let mut buf = [0u16; 85];
        let n = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buf) };
        if n > 1 {
            return match_language(&String::from_utf16_lossy(&buf[..(n as usize - 1)]));
        }
    }
    #[cfg(target_os = "macos")]
    {
        // An app started from Finder has no LANG: ask the system.
        let out = std::process::Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLocale"]).output().ok()?;
        return match_language(String::from_utf8_lossy(&out.stdout).trim());
    }
    #[allow(unreachable_code)]
    None
}

/// Use `code`'s catalog (English for `en` or an unknown code). Returns the language in use.
pub fn set(code: &str) -> &'static str {
    let found = LANGUAGES.iter().find(|(c, _)| *c == code).map(|(c, _)| *c).unwrap_or("en");
    let map = catalog(found).and_then(|text| serde_json::from_str::<HashMap<String, String>>(text).ok()).unwrap_or_default();
    // Leaked once per language change: a few kilobytes, for strings the window borrows forever.
    let map = map.into_iter().map(|(k, v)| (k, &*Box::leak(v.into_boxed_str()))).collect();
    *CURRENT.write().unwrap_or_else(|p| p.into_inner()) = Some(Current { map });
    found
}

/// `s` in the language in use; `s` itself when there is no translation.
pub fn tr(s: &'static str) -> &'static str {
    match &*CURRENT.read().unwrap_or_else(|p| p.into_inner()) {
        Some(c) => c.map.get(s).copied().unwrap_or(s),
        None => s,
    }
}

/// `template` in the language in use, with each `{name}` replaced by its value.
pub fn trf(template: &'static str, args: &[(&str, &str)]) -> String {
    let mut s = tr(template).to_string();
    for (name, value) in args {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

/// A font with the language's characters, when the window's own lacks them: Chinese and Japanese.
pub fn font_for(code: &str) -> Option<Vec<u8>> {
    if !matches!(code, "ja" | "zh-CN") {
        return None;
    }
    let candidates: &[&str] = if cfg!(windows) {
        if code == "ja" { &["C:\\Windows\\Fonts\\YuGothM.ttc", "C:\\Windows\\Fonts\\meiryo.ttc", "C:\\Windows\\Fonts\\msgothic.ttc"] } else { &["C:\\Windows\\Fonts\\msyh.ttc", "C:\\Windows\\Fonts\\simhei.ttf", "C:\\Windows\\Fonts\\simsun.ttc"] }
    } else if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/Hiragino Sans GB.ttc", "/System/Library/Fonts/PingFang.ttc", "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", "/Library/Fonts/Arial Unicode.ttf"]
    } else {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        ]
    };
    candidates.iter().find_map(|p| std::fs::read(p).ok())
}

/// Give egui the fonts `code` needs, after its own.
pub fn apply_fonts(ctx: &egui::Context, code: &str) -> bool {
    let mut fonts = egui::FontDefinitions::default();
    let Some(bytes) = font_for(code) else {
        ctx.set_fonts(fonts);
        return !matches!(code, "ja" | "zh-CN");
    };
    fonts.font_data.insert("language".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push("language".into());
    }
    ctx.set_fonts(fonts);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `tr("…")` in the source, as the string it stands for.
    fn asked() -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        let mut dirs = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && p.file_name().is_some_and(|n| n != "i18n.rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let mut rest = text.as_str();
                    while let Some(i) = rest.find("tr(\"").map(|i| (i, 4)).into_iter().chain(rest.find("trf(\"").map(|i| (i, 5))).min_by_key(|(i, _)| *i) {
                        let (i, len) = i;
                        // `tr`/`trf` themselves, not the end of `push_str` or `from_str`.
                        let whole = rest[..i].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                        rest = &rest[i + len..];
                        if !whole {
                            continue;
                        }
                        let mut s = String::new();
                        let mut chars = rest.chars();
                        while let Some(c) = chars.next() {
                            match c {
                                '"' => break,
                                '\\' => match chars.next() {
                                    Some('n') => s.push('\n'),
                                    Some(o) => s.push(o),
                                    None => {}
                                },
                                c => s.push(c),
                            }
                        }
                        out.insert(s);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn every_catalog_translates_every_string_asked_for_and_nothing_else() {
        let asked = asked();
        assert!(asked.len() > 80, "{} strings", asked.len());
        for (code, _) in LANGUAGES.iter().filter(|(c, _)| *c != "en") {
            let map: HashMap<String, String> = serde_json::from_str(catalog(code).unwrap()).unwrap_or_else(|e| panic!("{code}: {e}"));
            let missing: Vec<&String> = asked.iter().filter(|s| !map.contains_key(*s)).collect();
            assert!(missing.is_empty(), "{code} has no translation for {missing:?}");
            let stale: Vec<&String> = map.keys().filter(|k| !asked.contains(*k)).collect();
            assert!(stale.is_empty(), "{code} translates strings no longer asked for: {stale:?}");
            for (k, v) in &map {
                assert!(!v.trim().is_empty(), "{code}: {k:?} is empty");
                assert_eq!(k.matches('\n').count(), v.matches('\n').count(), "{code}: {k:?} and {v:?} break into lines differently");
                assert_eq!(k.ends_with('…'), v.ends_with('…'), "{code}: {k:?} → {v:?}: a ‘…’ means a dialog follows");
                let holes = |t: &str| {
                    let mut h: Vec<String> = t.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string())).collect();
                    h.sort();
                    h
                };
                assert_eq!(holes(k), holes(v), "{code}: {k:?} → {v:?} must keep its {{placeholders}}");
            }
        }
    }

    #[test]
    fn languages_are_chosen_from_the_systems_names() {
        assert_eq!(match_language("de_DE.UTF-8"), Some("de"));
        assert_eq!(match_language("pt_PT"), Some("pt-BR"));
        assert_eq!(match_language("zh_CN.UTF-8"), Some("zh-CN"));
        assert_eq!(match_language("zh-Hans-CN"), Some("zh-CN"));
        assert_eq!(match_language("zh_TW"), None);
        assert_eq!(match_language("ar_EG"), None);
        assert_eq!(match_language("C"), None);
        assert_eq!(match_language("ja-JP"), Some("ja"));
    }

    #[test]
    fn a_translation_is_found_and_english_stays_english() {
        // The catalog itself, not `set`: the window's language is shared by every test running.
        let de: HashMap<String, String> = serde_json::from_str(catalog("de").unwrap()).unwrap();
        assert_eq!(de["Pause"], "Anhalten");
        assert!(catalog("en").is_none(), "English is the source");
        assert!(LANGUAGES.iter().filter(|(c, _)| *c != "en").all(|(c, _)| catalog(c).is_some()));
        assert_eq!(tr("not in any catalog"), "not in any catalog");
    }
}
