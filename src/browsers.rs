use std::path::{Path, PathBuf};

use crate::applog::log;
use crate::model::{CookieSource, CookieStore, Keyring};

const FIREFOX_FAMILY: [(&str, &str); 5] = [
    ("Firefox", ".mozilla/firefox"),
    ("Zen", ".zen"),
    ("LibreWolf", ".librewolf"),
    ("Floorp", ".floorp"),
    ("Waterfox", ".waterfox"),
];

struct Chromium {
    label: &'static str,
    config_dir: &'static str,
    keyring: Keyring,
}

const CHROMIUM_FAMILY: [Chromium; 6] = [
    Chromium {
        label: "Chrome",
        config_dir: "google-chrome",
        keyring: Keyring {
            wallet_folder: "Chrome Keys",
            entry: "Chrome Safe Storage",
            application: "chrome",
        },
    },
    Chromium {
        label: "Chromium",
        config_dir: "chromium",
        keyring: Keyring {
            wallet_folder: "Chromium Keys",
            entry: "Chromium Safe Storage",
            application: "chromium",
        },
    },
    Chromium {
        label: "Brave",
        config_dir: "BraveSoftware/Brave-Browser",
        keyring: Keyring {
            wallet_folder: "Brave Keys",
            entry: "Brave Safe Storage",
            application: "brave",
        },
    },
    Chromium {
        label: "Edge",
        config_dir: "microsoft-edge",
        keyring: Keyring {
            wallet_folder: "Microsoft Edge Keys",
            entry: "Microsoft Edge Safe Storage",
            application: "microsoft-edge",
        },
    },
    Chromium {
        label: "Vivaldi",
        config_dir: "vivaldi",
        keyring: Keyring {
            wallet_folder: "Vivaldi Keys",
            entry: "Vivaldi Safe Storage",
            application: "vivaldi",
        },
    },
    Chromium {
        label: "Opera",
        config_dir: "opera",
        keyring: Keyring {
            wallet_folder: "Opera Keys",
            entry: "Opera Safe Storage",
            application: "opera",
        },
    },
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
    match std::fs::read_to_string(path) {
        Ok(text) => parse_ini(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            log(
                "read browser profiles",
                &format!("{}: {error}", path.display()),
            );
            Vec::new()
        }
    }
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

fn chromium_profiles(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut profiles: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "Default" && !name.starts_with("Profile ") {
                return None;
            }
            let db = ["Network/Cookies", "Cookies"]
                .iter()
                .map(|relative| entry.path().join(relative))
                .find(|path| path.is_file())?;
            Some((name, db))
        })
        .collect();
    profiles.sort();
    profiles
}

fn firefox_sources(home: &Path, config: Option<&Path>) -> Vec<CookieSource> {
    let mut roots: Vec<(&str, PathBuf)> = FIREFOX_FAMILY
        .iter()
        .map(|(name, dir)| (*name, home.join(dir)))
        .collect();
    if let Some(config) = config {
        roots.push(("Zen", config.join("zen")));
    }
    let mut sources = Vec::new();
    for (name, root) in roots {
        for (profile, dir) in firefox_profiles(&root) {
            sources.push(CookieSource {
                label: format!("{name} · {profile}"),
                browser: name.to_lowercase(),
                store: CookieStore::Firefox { profile: dir },
            });
        }
    }
    sources
}

fn chromium_sources(config: &Path) -> Vec<CookieSource> {
    let mut sources = Vec::new();
    for browser in CHROMIUM_FAMILY {
        for (profile, db) in chromium_profiles(&config.join(browser.config_dir)) {
            let label = if profile == "Default" {
                browser.label.to_owned()
            } else {
                format!("{} · {profile}", browser.label)
            };
            sources.push(CookieSource {
                label,
                browser: browser.label.to_lowercase(),
                store: CookieStore::Chromium {
                    db,
                    keyring: browser.keyring,
                },
            });
        }
    }
    sources
}

pub fn detect() -> Vec<CookieSource> {
    let config = dirs::config_dir();
    let mut sources = dirs::home_dir()
        .map(|home| firefox_sources(&home, config.as_deref()))
        .unwrap_or_default();
    if let Some(config) = &config {
        sources.extend(chromium_sources(config));
    }
    sources
}

pub fn resolve(name: &str) -> Option<CookieSource> {
    detect().into_iter().find(|source| {
        source.browser.eq_ignore_ascii_case(name) || source.label.eq_ignore_ascii_case(name)
    })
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
