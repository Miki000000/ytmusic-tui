use std::path::{Path, PathBuf};

use crate::model::CookieSource;

const FIREFOX_FAMILY: [(&str, &str); 5] = [
    ("Firefox", ".mozilla/firefox"),
    ("Zen", ".zen"),
    ("LibreWolf", ".librewolf"),
    ("Floorp", ".floorp"),
    ("Waterfox", ".waterfox"),
];

const CHROMIUM_FAMILY: [(&str, &str, &str); 6] = [
    ("Chrome", "google-chrome", "chrome"),
    ("Chromium", "chromium", "chromium"),
    ("Brave", "BraveSoftware/Brave-Browser", "brave"),
    ("Edge", "microsoft-edge", "edge"),
    ("Vivaldi", "vivaldi", "vivaldi"),
    ("Opera", "opera", "opera"),
];

struct Section {
    name: String,
    entries: Vec<(String, String)>,
}

impl Section {
    fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn parse_ini(text: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push(Section {
                name: name.to_owned(),
                entries: Vec::new(),
            });
        } else if let (Some((key, value)), Some(section)) =
            (line.split_once('='), sections.last_mut())
        {
            section.entries.push((key.to_owned(), value.to_owned()));
        }
    }
    sections
}

fn read_ini(path: &Path) -> Vec<Section> {
    std::fs::read_to_string(path)
        .map(|t| parse_ini(&t))
        .unwrap_or_default()
}

fn firefox_profiles(root: &Path) -> Vec<(String, PathBuf)> {
    let mut sections = read_ini(&root.join("profiles.ini"));
    sections.extend(read_ini(&root.join("installs.ini")));
    let installed_defaults: Vec<&str> = sections
        .iter()
        .filter(|s| s.name.starts_with("Install"))
        .filter_map(|s| s.get("Default"))
        .collect();
    let mut profiles: Vec<(bool, String, PathBuf)> = sections
        .iter()
        .filter(|s| s.name.starts_with("Profile"))
        .filter_map(|section| {
            let path = section.get("Path")?;
            let dir = if section.get("IsRelative") == Some("0") {
                PathBuf::from(path)
            } else {
                root.join(path)
            };
            let is_default =
                section.get("Default") == Some("1") || installed_defaults.contains(&path);
            let name = section.get("Name").unwrap_or(path).to_owned();
            dir.join("cookies.sqlite")
                .exists()
                .then_some((is_default, name, dir))
        })
        .collect();
    profiles.sort_by_key(|(is_default, ..)| !is_default);
    profiles.into_iter().map(|(_, n, d)| (n, d)).collect()
}

pub fn detect() -> Vec<CookieSource> {
    let mut sources = Vec::new();
    if let Some(home) = dirs::home_dir() {
        let mut roots: Vec<(&str, PathBuf)> = FIREFOX_FAMILY
            .iter()
            .map(|(name, dir)| (*name, home.join(dir)))
            .collect();
        if let Some(config) = dirs::config_dir() {
            roots.push(("Zen", config.join("zen")));
        }
        for (name, root) in roots {
            for (profile, dir) in firefox_profiles(&root) {
                sources.push(CookieSource {
                    label: format!("{name} · {profile}"),
                    arg: format!("firefox:{}", dir.display()),
                });
            }
        }
    }
    if let Some(config) = dirs::config_dir() {
        for (label, dir, arg) in CHROMIUM_FAMILY {
            if config.join(dir).is_dir() {
                sources.push(CookieSource {
                    label: label.to_owned(),
                    arg: arg.to_owned(),
                });
            }
        }
    }
    sources
}

pub fn resolve(name: &str) -> String {
    detect()
        .into_iter()
        .find(|s| {
            s.arg == name
                || s.label
                    .split(" · ")
                    .next()
                    .is_some_and(|b| b.eq_ignore_ascii_case(name))
        })
        .map_or_else(|| name.to_owned(), |s| s.arg)
}

#[cfg(test)]
mod tests {
    use super::parse_ini;

    #[test]
    fn parses_profile_sections() {
        let ini = "[Profile0]\nName=Default Profile\nIsRelative=1\nPath=abc.Default\nDefault=1\n\n[General]\nVersion=2\n";
        let sections = parse_ini(ini);
        assert_eq!(sections.len(), 2, "two sections expected");
        assert_eq!(
            sections.first().and_then(|p| p.get("Path")),
            Some("abc.Default"),
            "first profile path"
        );
        assert_eq!(
            sections.get(1).map(|p| p.name.as_str()),
            Some("General"),
            "second section name"
        );
    }
}
