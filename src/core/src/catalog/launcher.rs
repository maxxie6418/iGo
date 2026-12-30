//! Keep launch identity separate from search intent. Only fixed product aliases
//! and a small set of explicit maintenance actions survive classification.
use super::Rank;
use crate::AppEntry;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Uninstall,
    Repair,
    Update,
    Configure,
    Diagnose,
    Helper,
}

impl Purpose {
    fn terms(self) -> &'static [&'static str] {
        match self {
            Self::Uninstall => &["卸载程序", "卸载", "解除安装", "uninstaller", "uninstall"],
            Self::Repair => &["修复工具", "修复程序", "修复", "repair"],
            Self::Update => &[
                "更新程序",
                "更新器",
                "升级程序",
                "更新",
                "升级",
                "updater",
                "update",
            ],
            Self::Configure => &["配置工具", "配置程序", "配置", "configuration", "configure"],
            Self::Diagnose => &["诊断工具", "诊断程序", "诊断", "diagnostics", "diagnostic"],
            Self::Helper => &["辅助工具", "辅助程序", "辅助", "helper"],
        }
    }

    fn remainder(self, text: &str) -> Option<&str> {
        self.terms().iter().find_map(|&term| {
            text.strip_prefix(term)
                .or_else(|| text.strip_suffix(term))
                .map(|s| s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_')))
        })
    }

    fn from_label(label: &str, names: &std::collections::HashSet<String>) -> Option<Self> {
        // A bare "更新" or "配置" inside a title can describe a standalone
        // application. Only distinctive labels qualify without a target hint.
        use Purpose::*;
        [Uninstall, Repair, Update, Configure, Diagnose, Helper]
            .into_iter()
            .find(|purpose| {
                purpose.terms().iter().any(|&term| {
                    if matches!(term, "修复" | "更新" | "升级" | "配置" | "辅助" | "诊断")
                    {
                        return label
                            .strip_suffix(term)
                            .is_some_and(|base| names.contains(base.trim_end()));
                    }
                    if term.is_ascii() {
                        label == term
                            || label.strip_prefix(term).is_some_and(|s| s.starts_with(' '))
                            || label.strip_suffix(term).is_some_and(|s| s.ends_with(' '))
                    } else {
                        label.starts_with(term) || label.ends_with(term)
                    }
                })
            })
    }

    fn from_command(target: &str, args: &str) -> Option<Self> {
        use Purpose::*;
        for arg in args.split_ascii_whitespace() {
            match arg.trim_matches('"') {
                "--uninstall" | "-uninstall" | "/uninstall" | "/remove" => return Some(Uninstall),
                key if target == "msiexec" && msi_remove(key) => return Some(Uninstall),
                "--repair" | "-repair" | "/repair" => return Some(Repair),
                "--update" | "/update" => return Some(Update),
                "--configure" | "/configure" => return Some(Configure),
                _ => {}
            }
        }
        match target {
            "uninstall" | "uninstaller" | "uninst" | "unins" => Some(Uninstall),
            t if t
                .strip_prefix("unins")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())) =>
            {
                Some(Uninstall)
            }
            "repair" | "repairtool" => Some(Repair),
            // Electron's Update.exe --processStart App.exe is the main launcher.
            "update" | "updater" if args.is_empty() => Some(Update),
            "configtool" => Some(Configure),
            "diagnostics" => Some(Diagnose),
            _ => None,
        }
    }
}

fn msi_remove(arg: &str) -> bool {
    // Both "/x {product-code}" and "/x{product-code}" occur in Start menus.
    let Some(value) = arg.strip_prefix("/x").or_else(|| arg.strip_prefix("-x")) else {
        return false;
    };
    value.is_empty()
        || value
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .is_some_and(|id| {
                id.len() == 36
                    && id.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            b == b'-'
                        } else {
                            b.is_ascii_hexdigit()
                        }
                    })
            })
}

pub(super) struct Launcher {
    purpose: Option<Purpose>,
    products: &'static [&'static str],
}

impl Launcher {
    pub(super) fn new(
        entry: &AppEntry,
        hint: Option<(String, String)>,
        names: &std::collections::HashSet<String>,
    ) -> Self {
        let name = entry.name.trim().to_lowercase();
        let (target, args) = hint.unwrap_or_default();
        let target = target.to_ascii_lowercase();
        let args = args.to_ascii_lowercase();
        let identity = entry
            .id
            .strip_prefix("bundle:")
            .and_then(|s| s.split_once(':').map(|(id, _)| id))
            .or_else(|| {
                entry
                    .id
                    .strip_prefix("package:")
                    .and_then(|s| s.split_once('_').map(|(id, _)| id))
            })
            .unwrap_or_default()
            .to_ascii_lowercase();
        let component = identity.rsplit('.').next().unwrap_or_default();
        let purpose = Purpose::from_command(&target, &args)
            .or_else(|| Purpose::from_label(&name, names))
            .or_else(|| Purpose::from_label(component, names));
        let title = name.strip_prefix("adobe ").unwrap_or(&name).trim();
        let known = |product: &str| {
            title == product
                || title
                    .strip_prefix(product)
                    .and_then(|s| s.strip_prefix(' '))
                    .is_some_and(|version| {
                        version.starts_with(|c: char| c.is_ascii_digit())
                            || version.starts_with("cc")
                            || version.starts_with("cs")
                    })
        };
        let products: &'static [&'static str] =
            if target == "photoshop" || identity == "com.adobe.photoshop" || known("photoshop") {
                &["ps", "photoshop"]
            } else if target == "illustrator"
                || identity == "com.adobe.illustrator"
                || known("illustrator")
            {
                &["ai", "illustrator"]
            } else if target == "adobe premiere pro"
                || identity == "com.adobe.premierepro"
                || known("premiere pro")
            {
                &["pr", "premiere"]
            } else if target == "afterfx"
                || identity == "com.adobe.aftereffects"
                || known("after effects")
            {
                &["ae"]
            } else if identity == "com.microsoft.vscode" || name == "visual studio code" {
                &["vscode", "code"]
            } else if target == "cloudmusic"
                || identity == "com.netease.163music"
                || name == "网易云音乐"
            {
                &["网易云", "cloudmusic"]
            } else if matches!(target.as_str(), "wechat" | "weixin")
                || identity == "com.tencent.xinwechat"
            {
                &["wx", "wechat", "微信"]
            } else {
                &[]
            };
        Self { purpose, products }
    }

    pub(super) fn product(&self, query: &str) -> bool {
        self.products.contains(&query)
    }

    pub(super) fn auxiliary(&self) -> bool {
        self.purpose.is_some()
    }

    pub(super) fn explicit(&self, name: &str, query: &str) -> Option<Rank> {
        let action = self.purpose?;
        let qualifier = action.remainder(query)?;
        let product = action.remainder(name).unwrap_or(name);
        if query == name
            || !qualifier.is_empty() && (product == qualifier || self.product(qualifier))
        {
            Some(Rank::Exact)
        } else if product.contains(qualifier) {
            Some(Rank::Substring)
        } else {
            None
        }
    }
}
