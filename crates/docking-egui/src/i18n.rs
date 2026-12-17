//! 轻量多语言文案抽象（零外部 i18n 依赖）。
//!
//! 库层只提供 [`Locale`] 与 [`DockTexts`] 两类纯数据；渲染代码统一从
//! [`crate::EguiStyle::texts`] 读取文案，不在 `adapter` / `overlay` / `window`
//! 里硬编码英文。默认 [`DockTexts`] 保持英文（[`DockTexts::en_us`]），与既有
//! 调用方和旧单测完全向后兼容；应用可以按需替换为中文或自定义文案。

use docking_interaction::compass::CompassOption;

/// 界面语言标识。
///
/// 当前支持简体中文与英文；[`Locale::default`] 为 [`Locale::ZhCn`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    /// 简体中文（`zh-CN`）。
    #[default]
    ZhCn,
    /// 英文（`en-US`）。
    EnUs,
}

impl Locale {
    /// BCP 47 语言代码：`"zh-CN"` / `"en-US"`。
    pub fn code(&self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    /// 语言自身的显示名：`"简体中文"` / `"English"`。
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::EnUs => "English",
        }
    }
}

/// 库内所有可见文案的集合。
///
/// 字段全部公开为 `String`，调用方可以整体替换或只改其中一条。默认值与
/// [`DockTexts::en_us`] 一致，保证库既有调用方与旧单测的渲染文案不变。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockTexts {
    /// 浮窗没有任何可显示 tab 标题时的默认标题。
    pub floating_title: String,
    /// 浮窗标题拼接多个叶子标题时使用的分隔符。
    pub title_separator: String,
    /// 叶子停靠罗盘中心（并入）提示。
    pub compass_merge: String,
    /// 叶子停靠罗盘上方提示。
    pub compass_top: String,
    /// 叶子停靠罗盘下方提示。
    pub compass_bottom: String,
    /// 叶子停靠罗盘左侧提示。
    pub compass_left: String,
    /// 叶子停靠罗盘右侧提示。
    pub compass_right: String,
    /// 根外缘 4 键拆分提示。
    pub compass_root_split: String,
    /// 目标叶子策略禁止部分落点时的受限提示。
    pub compass_blocked: String,
    /// 目标叶子完全锁定（所有落点被禁止）时的受限提示。
    pub leaf_locked: String,
    /// tab 关闭按钮的悬停提示。
    pub close_tab: String,
    /// 浮窗关闭按钮的悬停提示。
    pub close_window: String,
}

impl Default for DockTexts {
    /// 默认保持英文文案，确保库既有调用方与全部既有单测向后兼容。
    fn default() -> Self {
        Self::en_us()
    }
}

impl DockTexts {
    /// 英文文案（`en-US`）。
    pub fn en_us() -> Self {
        Self {
            floating_title: "Floating".to_owned(),
            title_separator: " | ".to_owned(),
            compass_merge: "Merge".to_owned(),
            compass_top: "Top".to_owned(),
            compass_bottom: "Bottom".to_owned(),
            compass_left: "Left".to_owned(),
            compass_right: "Right".to_owned(),
            compass_root_split: "Root edge split".to_owned(),
            compass_blocked: "Restricted".to_owned(),
            leaf_locked: "Locked".to_owned(),
            close_tab: "Close tab".to_owned(),
            close_window: "Close window".to_owned(),
        }
    }

    /// 简体中文文案（`zh-CN`）。
    pub fn zh_cn() -> Self {
        Self {
            floating_title: "浮窗".to_owned(),
            title_separator: " | ".to_owned(),
            compass_merge: "合并".to_owned(),
            compass_top: "上".to_owned(),
            compass_bottom: "下".to_owned(),
            compass_left: "左".to_owned(),
            compass_right: "右".to_owned(),
            compass_root_split: "根外缘拆分".to_owned(),
            compass_blocked: "受限".to_owned(),
            leaf_locked: "已锁定".to_owned(),
            close_tab: "关闭标签".to_owned(),
            close_window: "关闭浮窗".to_owned(),
        }
    }

    /// 按 [`Locale`] 取对应语言的内置文案。
    pub fn for_locale(locale: Locale) -> Self {
        match locale {
            Locale::ZhCn => Self::zh_cn(),
            Locale::EnUs => Self::en_us(),
        }
    }

    /// 返回某个叶子罗盘选项对应的提示文案。
    pub fn compass_option(&self, option: CompassOption) -> &str {
        match option {
            CompassOption::Center => &self.compass_merge,
            CompassOption::Top => &self.compass_top,
            CompassOption::Bottom => &self.compass_bottom,
            CompassOption::Left => &self.compass_left,
            CompassOption::Right => &self.compass_right,
        }
    }

    /// 按固定顺序列出全部文案字段（用于完整性自检与测试）。
    pub fn all_fields(&self) -> [&str; 12] {
        [
            &self.floating_title,
            &self.title_separator,
            &self.compass_merge,
            &self.compass_top,
            &self.compass_bottom,
            &self.compass_left,
            &self.compass_right,
            &self.compass_root_split,
            &self.compass_blocked,
            &self.leaf_locked,
            &self.close_tab,
            &self.close_window,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_codes_and_names_are_stable() {
        assert_eq!(Locale::ZhCn.code(), "zh-CN");
        assert_eq!(Locale::EnUs.code(), "en-US");
        assert_eq!(Locale::ZhCn.display_name(), "简体中文");
        assert_eq!(Locale::EnUs.display_name(), "English");
        assert_eq!(Locale::default(), Locale::ZhCn);
    }

    #[test]
    fn built_in_texts_cover_all_fields_and_default_stays_english() {
        let en = DockTexts::en_us();
        let zh = DockTexts::zh_cn();
        for text in en.all_fields() {
            assert!(!text.is_empty(), "en_us 文案字段不得为空");
        }
        for text in zh.all_fields() {
            assert!(!text.is_empty(), "zh_cn 文案字段不得为空");
        }
        assert_eq!(DockTexts::default(), en);
        assert_eq!(DockTexts::for_locale(Locale::EnUs), en);
        assert_eq!(DockTexts::for_locale(Locale::ZhCn), zh);
        assert_ne!(en.floating_title, zh.floating_title);
        assert_ne!(en.close_tab, zh.close_tab);
        assert_ne!(en.close_window, zh.close_window);
        assert_ne!(en.compass_merge, zh.compass_merge);
        assert_ne!(en.compass_root_split, zh.compass_root_split);
    }

    #[test]
    fn compass_option_labels_follow_texts() {
        let zh = DockTexts::zh_cn();
        assert_eq!(zh.compass_option(CompassOption::Center), "合并");
        assert_eq!(zh.compass_option(CompassOption::Top), "上");
        assert_eq!(zh.compass_option(CompassOption::Bottom), "下");
        assert_eq!(zh.compass_option(CompassOption::Left), "左");
        assert_eq!(zh.compass_option(CompassOption::Right), "右");
        let en = DockTexts::en_us();
        assert_eq!(en.compass_option(CompassOption::Center), "Merge");
        assert_eq!(en.compass_option(CompassOption::Right), "Right");
    }
}
