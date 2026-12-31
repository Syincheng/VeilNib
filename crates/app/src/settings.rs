//! Keep application preferences separate from documents and session-only rules.
use gpui::{App, Window};
use gpui_component::{Theme, ThemeMode};
use privacy_redaction::{MAX_BYTES, RuleConfig, Rules, SensitiveKind as Kind, Style};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub type Message = &'static str;
pub type Outcome<T> = Result<T, Message>;
pub const TYPES: [(Kind, &str); 14] = [
    (Kind::Person, "姓名"),
    (Kind::Org, "机构"),
    (Kind::Address, "地址"),
    (Kind::Phone, "手机号"),
    (Kind::Email, "邮箱"),
    (Kind::IdCard, "身份证"),
    (Kind::Card, "银行卡"),
    (Kind::Ip, "IP 地址"),
    (Kind::Account, "账号"),
    (Kind::Secret, "密钥"),
    (Kind::Url, "网址"),
    (Kind::Date, "日期"),
    (Kind::BusinessId, "业务编号"),
    (Kind::Custom, "自定义"),
];

pub fn name(kind: Kind) -> &'static str {
    TYPES
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or("其他", |(_, s)| *s)
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    #[default]
    Mask,
    Placeholders,
    Partial,
}
impl Format {
    pub fn style(self) -> Style {
        match self {
            Self::Mask => Style::Mask,
            Self::Placeholders => Style::Placeholders,
            Self::Partial => Style::PartialMask,
        }
    }
}
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    #[default]
    Standard,
    Compact,
    Fine,
}
impl Quality {
    pub fn dpi(self) -> u32 {
        match self {
            Self::Standard => 300,
            Self::Compact => 150,
            Self::Fine => 450,
        }
    }
}
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
pub enum TextLimit {
    OneMiB,
    #[default]
    OneGb,
}
impl TextLimit {
    pub fn label(self) -> &'static str {
        match self {
            Self::OneMiB => "1 MiB",
            Self::OneGb => "1 GB",
        }
    }
    pub fn bytes(self) -> usize {
        match self {
            Self::OneMiB => 1 << 20,
            Self::OneGb => MAX_BYTES,
        }
    }
    pub fn check(self, bytes: usize) -> Outcome<()> {
        if bytes > self.bytes() {
            return Err(match self {
                Self::OneMiB => "文本超过 1 MiB，可在「设置」中将文本大小上限调为 1 GB",
                Self::OneGb => "文本超过 1 GB，请分段后再试",
            });
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub appearance: Appearance,
    pub format: Format,
    pub quality: Quality,
    pub disabled: BTreeSet<Kind>,
    pub text_limit: TextLimit,
    pub large_text: bool,
    pub use_jpeg: bool,
    pub cpu_only: bool,
    pub compact_sidebar: bool,
}

pub fn private_dir(path: &Path) -> Outcome<()> {
    const ERROR: &str = "无法创建私有设置目录，检查文件权限";
    if !path.is_absolute() {
        return Err(ERROR);
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| ERROR)?;
    let info = fs::symlink_metadata(path).map_err(|_| ERROR)?;
    if !info.is_dir()
        || info.uid() != unsafe { libc::geteuid() }
        || info.permissions().mode() & 0o077 != 0
    {
        return Err(ERROR);
    }
    Ok(())
}

pub fn home() -> PathBuf {
    // The app is run as a logged-in user. Never fall back to a shared temp folder.
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_default()
}

impl Preferences {
    pub fn apply(&self, window: Option<&mut Window>, cx: &mut App) {
        match self.appearance {
            Appearance::System => Theme::sync_system_appearance(window, cx),
            Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
            Appearance::Dark => Theme::change(ThemeMode::Dark, window, cx),
        }
    }
    pub fn load(dir: &Path) -> Outcome<Self> {
        const ERROR: &str = "设置文件异常，已使用默认设置";
        private_dir(dir)?;
        let path = dir.join("preferences.toml");
        let info = match fs::symlink_metadata(&path) {
            Ok(info) => info,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(ERROR),
        };
        if !info.is_file() || info.len() > 65536 {
            return Err(ERROR);
        }
        toml::from_str(&fs::read_to_string(path).map_err(|_| ERROR)?).map_err(|_| ERROR)
    }
    pub fn save(&self, dir: &Path) -> Outcome<()> {
        const ERROR: &str = "设置写入失败，本次更改只在当前窗口生效";
        let body = toml::to_string(self).map_err(|_| ERROR)?;
        write_private(dir, "preferences.toml", body.as_bytes(), ERROR)
    }
}

pub(super) fn write_private(dir: &Path, name: &str, bytes: &[u8], error: Message) -> Outcome<()> {
    private_dir(dir)?;
    let prefix = format!(".settings-v1-{}-", std::process::id());
    let mut f = tempfile::Builder::new()
        .prefix(&prefix)
        .rand_bytes(16)
        .tempfile_in(dir)
        .map_err(|_| error)?;
    f.write_all(bytes)
        .and_then(|_| f.as_file().sync_all())
        .map_err(|_| error)?;
    f.persist(dir.join(name)).map_err(|_| error)?;
    Ok(())
}

/// One line per entry. A label is optional. A tab allows a literal colon in a term.
pub fn compile_rules(words: &str, expressions: &str) -> Outcome<RuleConfig> {
    let mut cfg = RuleConfig::default();
    for (body, pattern) in [(words, false), (expressions, true)] {
        if body.len() > (1 << 20) {
            return Err("规则内容超过 1 MiB");
        }
        for line in body.lines().filter(|s| !s.trim().is_empty()) {
            let line = line.trim();
            let pair = line.split_once('\t').or_else(|| line.split_once('：'));
            let (kind, value) = match pair {
                Some((label, rest)) => {
                    let kind = TYPES
                        .iter()
                        .find(|(kind, s)| {
                            label.trim() == *s || label.trim().eq_ignore_ascii_case(kind.label())
                        })
                        .map(|r| r.0)
                        .ok_or("无法识别规则类别，请使用上方列出的类别名称")?;
                    (kind, rest.trim())
                }
                None => (Kind::Custom, line),
            };
            if value.is_empty() {
                return Err("规则内容不能为空");
            }
            if pattern {
                cfg.patterns.push((value.to_owned(), kind))
            } else {
                cfg.dictionary.push((value.to_owned(), kind))
            }
        }
    }
    Rules::new(cfg.clone()).map_err(|e| match e {
        privacy_redaction::EngineError::InvalidDictionary => "词条重复或为空，请检查词典",
        privacy_redaction::EngineError::RuleLimit => "规则过多或过长，请缩减后再试",
        _ => "正则表达式无效或允许空匹配，请检查后再试",
    })?;
    Ok(cfg)
}
