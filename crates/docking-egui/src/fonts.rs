//! 系统 CJK 字体自动探测与 fallback 挂载辅助。
//!
//! 本模块零外部依赖、不内嵌任何字体文件：运行时按操作系统探测系统自带字体，
//! 通过实际排版探针确认字体能覆盖常用汉字后，再以
//! [`egui::FontPriority::Lowest`] 追加到 [`egui::FontFamily::Proportional`] 与
//! [`egui::FontFamily::Monospace`] 的 fallback 尾部（保留默认西文字体在前）。
//!
//! 探测不到任何可用字体时返回 [`CjkFontStatus::NotFound`]，不 panic、不影响
//! 应用继续运行；调用方（例如 Demo）可据此提示用户切换英文界面。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, FontData, FontDefinitions, FontFamily, FontId, FontInsert, FontPriority};

/// 探针文本：覆盖 Demo 常用简体汉字，用来确认候选字体确有字形而不是 tofu。
const PROBE_TEXT: &str = "中文简体停靠浮窗标签资源管理器编辑器控制台关闭布局参数保存恢复";

/// 挂载到 egui 字体表里的 fallback 键名。
const FALLBACK_FONT_NAME: &str = "docking-system-cjk-fallback";

/// 系统 CJK 字体挂载结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CjkFontStatus {
    /// 已成功挂载系统 CJK 字体作为 fallback。
    Installed {
        /// 实际加载的字体文件路径。
        path: String,
        /// 该字体文件内使用的 face 索引（`.ttc` 集合可能使用非 0 索引）。
        index: u32,
    },
    /// 未找到任何可解析且能覆盖常用汉字的系统 CJK 字体。
    NotFound,
}

impl CjkFontStatus {
    /// 是否已成功挂载字体。
    pub fn is_installed(&self) -> bool {
        matches!(self, Self::Installed { .. })
    }

    /// 已挂载字体的路径；未挂载时返回 `None`。
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Installed { path, .. } => Some(path),
            Self::NotFound => None,
        }
    }
}

/// 按当前操作系统返回候选 CJK 字体路径（按优先顺序）。
///
/// - Windows：`%WINDIR%\Fonts` 下的 `msyh.ttc`、`msyhbd.ttc`、`simhei.ttf`、
///   `simsun.ttc`、`Deng.ttf`；
/// - macOS：`PingFang.ttc`、`STHeiti Light.ttc`、`Hiragino Sans GB.ttc`；
/// - 其他（Linux 等）：常见 `NotoSansCJK` / `WenQuanYi` / `DroidSansFallback` 路径。
pub fn system_cjk_font_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var_os("WINDIR")
            .or_else(|| std::env::var_os("SystemRoot"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let fonts_dir = windir.join("Fonts");
        for file in [
            "msyh.ttc",
            "msyhbd.ttc",
            "simhei.ttf",
            "simsun.ttc",
            "Deng.ttf",
        ] {
            paths.push(fonts_dir.join(file));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for path in [
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ] {
            paths.push(PathBuf::from(path));
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        for path in [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/truetype/droid/DroidSansFallback.ttf",
        ] {
            paths.push(PathBuf::from(path));
        }
    }
    paths
}

/// 自动探测当前系统自带 CJK 字体并挂载为 fallback。
///
/// 按 [`system_cjk_font_paths`] 的顺序逐个尝试；找到第一个可解析且通过中文
/// 排版探针的字体后安装并返回 [`CjkFontStatus::Installed`]，否则返回
/// [`CjkFontStatus::NotFound`]。本函数不 panic。
pub fn install_system_cjk_fallback(ctx: &Context) -> CjkFontStatus {
    install_cjk_fallback_from_paths(ctx, &system_cjk_font_paths())
}

/// 按给定路径列表尝试挂载 CJK fallback 字体（可测试重载）。
///
/// 每个候选文件会先读入内存，再在独立探针 [`Context`] 上验证 glyph 覆盖；
/// 验证通过后才通过 [`Context::add_font`] 追加到目标 `ctx` 的
/// `Proportional` 与 `Monospace` fallback 尾部。空列表、缺失文件、非法字体
/// 或覆盖面不足都会跳过并最终返回 [`CjkFontStatus::NotFound`]，不会 panic。
pub fn install_cjk_fallback_from_paths(ctx: &Context, paths: &[PathBuf]) -> CjkFontStatus {
    for path in paths {
        if let Some((blob, index)) = select_supported_face(path) {
            let data = FontData::from_blob(blob, index);
            let insert = FontInsert::new(
                FALLBACK_FONT_NAME,
                data,
                vec![
                    egui::InsertFontFamily {
                        family: FontFamily::Proportional,
                        priority: FontPriority::Lowest,
                    },
                    egui::InsertFontFamily {
                        family: FontFamily::Monospace,
                        priority: FontPriority::Lowest,
                    },
                ],
            );
            ctx.add_font(insert);
            return CjkFontStatus::Installed {
                path: path.display().to_string(),
                index,
            };
        }
    }
    CjkFontStatus::NotFound
}

/// 读取候选字体文件并选出第一个能通过中文探针的 face 索引。
fn select_supported_face(path: &Path) -> Option<(Arc<Vec<u8>>, u32)> {
    let bytes = std::fs::read(path).ok()?;
    let indices = supported_face_indices(&bytes)?;
    let blob = Arc::new(bytes);
    indices
        .into_iter()
        .find(|index| probe_face(&blob, *index))
        .map(|index| (blob, index))
}

/// 校验字体文件魔数并返回可尝试的 face 索引范围。
///
/// 非法 / 截断文件在进入 epaint 解析前直接拒绝；`.ttc` 集合读取头部 `numFonts`
/// 防止越界索引。常见 sfnt 单字体（TrueType / OpenType CFF / `true`）只尝试 0。
fn supported_face_indices(bytes: &[u8]) -> Option<Vec<u32>> {
    if bytes.len() < 4 {
        return None;
    }
    match &bytes[..4] {
        b"ttcf" => {
            if bytes.len() < 12 {
                return None;
            }
            let num_fonts = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
            if num_fonts == 0 {
                return None;
            }
            Some((0..num_fonts.min(4)).collect())
        }
        b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"typ1" => Some(vec![0]),
        _ => None,
    }
}

/// 在独立探针上下文里验证字体可解析且覆盖常用汉字。
///
/// epaint / harfrust 对损坏字体数据会直接 panic；探针上下文是局部临时对象，
/// 这里用 `catch_unwind` 兜底并把 panic 视为该 face 不支持，确保公开安装入口
/// 对任意非法文件都只返回 [`CjkFontStatus::NotFound`] 而不向调用方传播 panic。
fn probe_face(blob: &Arc<Vec<u8>>, index: u32) -> bool {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut definitions = FontDefinitions::default();
        definitions.font_data.insert(
            FALLBACK_FONT_NAME.to_owned(),
            Arc::new(FontData::from_blob(blob.clone(), index)),
        );
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            definitions
                .families
                .entry(family)
                .or_default()
                .push(FALLBACK_FONT_NAME.to_owned());
        }
        let probe = Context::default();
        probe.set_fonts(definitions);
        probe.fonts_mut(|fonts| {
            let font_id = FontId::proportional(16.0);
            fonts.has_glyphs(&font_id, PROBE_TEXT)
        })
    }));
    result.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontFamily;

    #[test]
    fn empty_or_missing_paths_degrade_to_not_found() {
        let ctx = Context::default();
        let status = install_cjk_fallback_from_paths(&ctx, &[]);
        assert_eq!(status, CjkFontStatus::NotFound);
        assert!(!status.is_installed());
        assert!(status.path().is_none());

        let missing = vec![
            PathBuf::from("definitely/not/a/real/font/path-one.ttf"),
            PathBuf::from("definitely/not/a/real/font/path-two.ttc"),
        ];
        let status = install_cjk_fallback_from_paths(&ctx, &missing);
        assert_eq!(status, CjkFontStatus::NotFound);
        // 探测失败不得污染调用方字体表。
        let has_fallback = ctx.fonts_mut(|fonts| {
            fonts
                .definitions()
                .font_data
                .contains_key(FALLBACK_FONT_NAME)
        });
        assert!(!has_fallback);
    }

    #[test]
    fn existing_but_invalid_font_file_returns_not_found_without_panic() {
        let non_font = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(non_font.is_file(), "测试前提：非字体文件应存在");
        let ctx = Context::default();
        let status = install_cjk_fallback_from_paths(&ctx, &[non_font]);
        assert_eq!(status, CjkFontStatus::NotFound);

        assert_eq!(supported_face_indices(b"package"), None);
        assert_eq!(supported_face_indices(&[0, 1]), None);
        assert_eq!(supported_face_indices(&[0, 1, 0, 0]), Some(vec![0]));
        assert_eq!(
            supported_face_indices(b"ttcf\x00\x00\x00\x00\x00\x00\x00\x00"),
            None
        );
        assert_eq!(
            supported_face_indices(b"ttcf\x00\x00\x00\x00\x00\x00\x00\x02"),
            Some(vec![0, 1])
        );
    }

    #[test]
    fn system_candidate_paths_are_non_empty() {
        let paths = system_cjk_font_paths();
        assert!(!paths.is_empty());
        assert!(paths.iter().all(|path| path.is_absolute()));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_system_cjk_font_installs_and_layouts_chinese_text() {
        let ctx = Context::default();
        let status = install_system_cjk_fallback(&ctx);
        let CjkFontStatus::Installed { path, .. } = &status else {
            panic!("当前 Windows 环境应能探测到系统 CJK 字体，实际: {status:?}");
        };
        assert!(Path::new(path).is_file(), "挂载的字体文件应存在: {path}");

        let sample = "停靠布局：简体中文标签与浮窗";
        let mut supported = false;
        let mut laid_out_width = 0.0_f32;
        ctx.fonts_mut(|fonts| {
            let proportional = FontId::proportional(16.0);
            let monospace = FontId::monospace(16.0);
            supported =
                fonts.has_glyphs(&proportional, sample) && fonts.has_glyphs(&monospace, sample);
            laid_out_width = fonts
                .layout_no_wrap(sample.to_owned(), proportional, egui::Color32::WHITE)
                .size()
                .x;
        });
        assert!(
            supported,
            "挂载后的 Proportional/Monospace 应覆盖中文样本字形"
        );
        assert!(laid_out_width > 0.0, "中文样本排版宽度应大于 0");

        // 字体确实追加在 fallback 尾部，不抢占默认西文字体。
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            let families = ctx.fonts_mut(|fonts| {
                fonts
                    .definitions()
                    .families
                    .get(&family)
                    .cloned()
                    .unwrap_or_default()
            });
            assert_eq!(
                families.last().map(String::as_str),
                Some(FALLBACK_FONT_NAME),
                "{family:?} 的 CJK fallback 必须在末尾"
            );
            assert!(families.len() >= 2);
        }
    }
}
