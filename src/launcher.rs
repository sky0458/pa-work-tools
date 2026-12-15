use anyhow::{bail, ensure, Context, Result};
use pinyin::ToPinyinMulti;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub group: String,
    pub target: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub hotkey: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub groups: Vec<String>,
    pub items: Vec<Item>,
    pub locked: bool,
    pub compact: bool,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            groups: vec!["常用".into()],
            items: vec![],
            locked: false,
            compact: false,
        }
    }
}

pub fn clean(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

fn valid_target(s: &str) -> bool {
    if !clean(s, 4096) || s.trim() != s {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Url::parse(s)
            .is_ok_and(|u| u.has_host() && u.username().is_empty() && u.password().is_none());
    }
    if !Path::new(s).is_absolute() || s.starts_with(r"\\") || s.starts_with("//") {
        return false;
    }
    #[cfg(windows)]
    if !matches!(Path::new(s).components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_)))
        || s[2..].contains(':')
    {
        return false;
    }
    true
}

impl Library {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.groups.is_empty() && self.groups.len() <= 100,
            "需要 1–100 个分组"
        );
        ensure!(self.items.len() <= 2000, "最多 2000 个项目");
        let mut groups = BTreeSet::new();
        for g in &self.groups {
            ensure!(clean(g, 40) && groups.insert(g), "分组名重复或无效");
        }
        let mut ids = BTreeSet::new();
        for i in &self.items {
            ensure!(
                Uuid::parse_str(&i.id).is_ok() && ids.insert(&i.id),
                "条目标识重复或无效"
            );
            ensure!(
                groups.contains(&i.group) && clean(&i.name, 80),
                "名称或所属分组无效"
            );
            ensure!(
                valid_target(&i.target),
                "仅支持本机绝对路径或 HTTP(S) 网址，不能内嵌账号"
            );
        }
        Ok(())
    }

    pub fn search_keys(&self) -> BTreeMap<&str, Vec<String>> {
        self.items
            .iter()
            .map(|i| (i.id.as_str(), variants(&i.name)))
            .collect()
    }

    pub fn launch(&self, id: &str, reveal: bool) -> Result<()> {
        let item = self
            .items
            .iter()
            .find(|i| i.id == id)
            .context("启动项已不存在")?;
        let path = Path::new(&item.target);
        ensure!(valid_target(&item.target), "目标不合法");
        let target = if path.is_absolute() {
            ensure!(path.try_exists()?, "本地项目已移动或删除，请编辑路径");
            if reveal {
                path.parent()
                    .and_then(Path::to_str)
                    .context("没有上级目录")?
            } else {
                &item.target
            }
        } else {
            ensure!(!reveal, "网址没有本地目录");
            &item.target
        };
        // One validated argument. No expansion, no shell command line, no elevation.
        #[cfg(target_os = "macos")]
        {
            let mut child = std::process::Command::new("/usr/bin/open")
                .arg(target)
                .spawn()?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        #[cfg(windows)]
        unsafe {
            use windows::{
                core::{HSTRING, PCWSTR},
                Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            };
            let text = HSTRING::from(target);
            let result = ShellExecuteW(
                None,
                PCWSTR::null(),
                &text,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            ensure!(result.0 as isize > 32, "Windows 无法打开此目标");
        }
        Ok(())
    }
}

/// Full spelling and initials, bounded even for adversarial polyphonic names.
fn variants(name: &str) -> Vec<String> {
    let mut words = vec![(String::new(), String::new())];
    for c in name.chars().filter(|c| !c.is_whitespace()) {
        let choices: Vec<_> = match c.to_pinyin_multi() {
            Some(list) => list
                .into_iter()
                .map(|p| p.plain().to_owned())
                .take(8)
                .collect(),
            None => vec![c.to_lowercase().to_string()],
        };
        let mut next = BTreeSet::new();
        'expand: for (full, head) in &words {
            for opt in &choices {
                let mut initial = head.clone();
                if let Some(ch) = opt.chars().next() {
                    initial.push(ch);
                }
                next.insert((format!("{full}{opt}"), initial));
                if next.len() == 16 {
                    break 'expand;
                }
            }
        }
        words = next.into_iter().collect();
    }
    words.into_iter().flat_map(|(a, b)| [a, b]).collect()
}

#[derive(Deserialize)]
struct Legacy {
    groups: Vec<LegacyGroup>,
}
#[derive(Deserialize)]
struct LegacyGroup {
    name: String,
    #[serde(default)]
    items: Vec<LegacyItem>,
}
#[derive(Deserialize)]
struct LegacyItem {
    name: String,
    target: Option<String>,
}

#[derive(Serialize)]
pub struct Preview {
    pub library: Library,
    pub skipped: usize,
}

/// Never import arguments, credentials, hotkeys, shell actions or login flags.
pub fn preview(bytes: &[u8]) -> Result<Preview> {
    let (mut library, mut skipped) = (Library::default(), 0);
    library.groups.clear();
    let incoming = if let Ok(l) = serde_json::from_slice::<Library>(bytes) {
        l.validate()?;
        l.groups
            .into_iter()
            .map(|g| {
                let items = l
                    .items
                    .iter()
                    .filter(|i| i.group == g)
                    .map(|i| LegacyItem {
                        name: i.name.clone(),
                        target: Some(i.target.clone()),
                    })
                    .collect();
                LegacyGroup { name: g, items }
            })
            .collect()
    } else {
        serde_json::from_slice::<Legacy>(bytes)
            .context("需要本工具或 Rolan 导出的 JSON")?
            .groups
    };
    for g in incoming {
        if !clean(&g.name, 40) {
            skipped += g.items.len();
            continue;
        }
        if !library.groups.contains(&g.name) {
            library.groups.push(g.name.clone());
        }
        for item in g.items {
            let target = item.target.unwrap_or_default();
            if !valid_target(&target) || !clean(&item.name, 80) {
                skipped += 1;
                continue;
            }
            library.items.push(Item {
                id: Uuid::new_v4().to_string(),
                group: g.name.clone(),
                name: item.name,
                target,
                ..Item::default()
            });
        }
    }
    if library.items.is_empty() {
        bail!("没有可用的本机项目或网址")
    }
    library.validate()?;
    Ok(Preview { library, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_is_bounded_and_chinese_friendly() {
        let entries = variants("工具");
        assert!(entries.contains(&"gongju".to_owned()));
        assert!(entries.contains(&"gj".to_owned()));
        assert!(variants(&"重行".repeat(25)).len() <= 32);
    }
    #[test]
    fn never_imports_script_urls_or_system_actions() {
        let p = preview(br#"{"groups":[{"name":"A","items":[
            {"name":"x","target":"javascript:bad()"}, {"name":"y","system_action":"power"},
            {"name":"z","target":"https://example.invalid/","hotkey":"F1","launch":{"args":"unsafe"}}
        ]}]}"#).unwrap();
        assert_eq!(p.skipped, 2);
        assert_eq!(p.library.items.len(), 1);
        assert_eq!(p.library.items[0].hotkey, "");
        for path in [
            "x.txt",
            "file://server/a",
            "https://example@host.invalid",
            "https://x\n",
            r"\\host\file",
        ] {
            assert!(!valid_target(path));
        }
    }
}
