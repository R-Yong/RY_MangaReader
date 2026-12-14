// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! 圖片縮放濾鏡（F-01）。介面參考 MangaMeeya 的「調整尺寸濾鏡」。
//! 另含明度調整（F-09：亮度、對比、Gamma、自動色階），縮放之後以查表方式套用。
//!
//! 濾鏡在背景執行緒「解碼之後、切塊上傳貼圖之前」套用，原始檔案不會被改動。
//! 動畫（GIF／動態 WebP）、影片、PDF 不套用：動畫每格都重算太耗記憶體，
//! PDF 本來就是依顯示需要重新繪製的向量內容。

use image::imageops::FilterType;
use image::RgbaImage;
use std::ops::RangeInclusive;

/// 縮放比例（%）可設定的範圍
pub const SCALE_RANGE: RangeInclusive<u32> = 10..=400;
/// 寬度／長度（像素）可設定的範圍。實際輸出仍受 `MAX_TEXTURE_SIDE` 等安全上限再限制一次。
pub const SIDE_RANGE: RangeInclusive<u32> = 16..=8192;
/// 明度濾鏡：亮度與對比（-100～100，0 為不變）、Gamma（百分比，100 = 1.0）
pub const BRIGHTNESS_RANGE: RangeInclusive<i32> = -100..=100;
pub const CONTRAST_RANGE: RangeInclusive<i32> = -100..=100;
pub const GAMMA_RANGE: RangeInclusive<u32> = 20..=500;
/// 自動色階時，最暗與最亮各略過多少比例的像素（掃描雜點不影響結果）
const AUTO_LEVELS_CLIP: f64 = 0.005;

/// 依哪個值決定輸出尺寸
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterBasis {
    /// 依縮放比例
    Scale,
    /// 依寬與長：等比例縮放到放得進「寬 × 長」的方框（不變形）
    WidthHeight,
    /// 依寬度，長度等比例
    Width,
    /// 依長度，寬度等比例
    Height,
}

impl FilterBasis {
    pub const ALL: [FilterBasis; 4] = [
        FilterBasis::Scale,
        FilterBasis::WidthHeight,
        FilterBasis::Width,
        FilterBasis::Height,
    ];

    pub fn code(self) -> &'static str {
        match self {
            FilterBasis::Scale => "scale",
            FilterBasis::WidthHeight => "width_height",
            FilterBasis::Width => "width",
            FilterBasis::Height => "height",
        }
    }

    pub fn from_code(code: &str) -> Option<FilterBasis> {
        FilterBasis::ALL.into_iter().find(|b| b.code() == code)
    }
}

/// 八種重採樣演算法（順序與介面上的排列相同）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterAlgo {
    Nearest,
    /// 依面積加權平均（每個輸出像素依它覆蓋原圖的面積比例取平均）。
    /// 名稱沿用 MangaMeeya；Windows GDI 的 HALFTONE 是它自家的引擎，實測結果比面積平均銳利一些，
    /// 無法精確重現，這裡採用定義明確、各平台結果一致的面積平均。
    Halftone,
    /// 整數格平均：每個來源像素只歸給一個輸出像素
    BoxAverage,
    Lanczos3,
    Bicubic,
    Bilinear,
    BoxSharpenWeak,
    BoxSharpenStrong,
}

impl FilterAlgo {
    pub const ALL: [FilterAlgo; 8] = [
        FilterAlgo::Nearest,
        FilterAlgo::Halftone,
        FilterAlgo::BoxAverage,
        FilterAlgo::Lanczos3,
        FilterAlgo::Bicubic,
        FilterAlgo::Bilinear,
        FilterAlgo::BoxSharpenWeak,
        FilterAlgo::BoxSharpenStrong,
    ];

    pub fn code(self) -> &'static str {
        match self {
            FilterAlgo::Nearest => "nearest",
            FilterAlgo::Halftone => "halftone",
            FilterAlgo::BoxAverage => "box",
            FilterAlgo::Lanczos3 => "lanczos3",
            FilterAlgo::Bicubic => "bicubic",
            FilterAlgo::Bilinear => "bilinear",
            FilterAlgo::BoxSharpenWeak => "box_sharpen_weak",
            FilterAlgo::BoxSharpenStrong => "box_sharpen_strong",
        }
    }

    pub fn from_code(code: &str) -> Option<FilterAlgo> {
        FilterAlgo::ALL.into_iter().find(|a| a.code() == code)
    }

    /// 介面上顯示的名稱（繁體中文；其他語言由 `tr()` 翻譯）
    pub fn label(self) -> &'static str {
        match self {
            FilterAlgo::Nearest => "相近像素演算法",
            FilterAlgo::Halftone => "HALFTONE演算法",
            FilterAlgo::BoxAverage => "平均像素演算法",
            FilterAlgo::Lanczos3 => "Lanczos3演算法",
            FilterAlgo::Bicubic => "三次補間演算法",
            FilterAlgo::Bilinear => "線性補正演算法",
            FilterAlgo::BoxSharpenWeak => "平均像素演算法+弱銳利化",
            FilterAlgo::BoxSharpenStrong => "平均像素演算法+強銳利化",
        }
    }
}

/// 濾鏡設定。`enabled` 為 false 時其他欄位仍保留，重新啟用時沿用。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FilterSettings {
    pub enabled: bool,
    /// 縮放比例（%）
    pub scale: u32,
    pub width: u32,
    pub height: u32,
    pub basis: FilterBasis,
    pub algo: FilterAlgo,
    /// 明度濾鏡（和縮放各自開關）。舊掃描本常偏灰偏暗，用來拉回對比。
    pub tone_enabled: bool,
    pub brightness: i32,
    pub contrast: i32,
    /// Gamma × 100。大於 100 讓中間調變亮，小於 100 變暗。
    pub gamma: u32,
    /// 自動色階：依每張圖自己的明暗分布，把最暗拉到黑、最亮拉到白
    pub auto_levels: bool,
}

impl Default for FilterSettings {
    fn default() -> Self {
        FilterSettings {
            enabled: false,
            scale: 100,
            width: 640,
            height: 480,
            basis: FilterBasis::Scale,
            algo: FilterAlgo::BoxAverage,
            tone_enabled: false,
            brightness: 0,
            contrast: 0,
            gamma: 100,
            auto_levels: false,
        }
    }
}

impl FilterSettings {
    /// 把數值限制在介面允許的範圍內（設定檔被手動改壞時也不會出錯）
    pub fn clamped(mut self) -> Self {
        self.scale = self.scale.clamp(*SCALE_RANGE.start(), *SCALE_RANGE.end());
        self.width = self.width.clamp(*SIDE_RANGE.start(), *SIDE_RANGE.end());
        self.height = self.height.clamp(*SIDE_RANGE.start(), *SIDE_RANGE.end());
        self.brightness = self
            .brightness
            .clamp(*BRIGHTNESS_RANGE.start(), *BRIGHTNESS_RANGE.end());
        self.contrast = self
            .contrast
            .clamp(*CONTRAST_RANGE.start(), *CONTRAST_RANGE.end());
        self.gamma = self.gamma.clamp(*GAMMA_RANGE.start(), *GAMMA_RANGE.end());
        self
    }

    /// 明度濾鏡是否真的會改變畫面（全部為預設值時跳過，省下整張圖的計算）
    pub fn tone_active(&self) -> bool {
        let s = self.clamped();
        s.tone_enabled && (s.brightness != 0 || s.contrast != 0 || s.gamma != 100 || s.auto_levels)
    }

    /// 縮放或明度任一個有開，這一頁就要套用濾鏡
    pub fn any_active(&self) -> bool {
        self.enabled || self.tone_active()
    }

    /// 依設定算出原圖 `w × h` 要輸出成多大（至少 1 × 1，長寬比不變）。
    /// 這裡不套用安全上限，呼叫端要再交給 `decoded_target_size` 限制一次。
    pub fn target_size(&self, w: u32, h: u32) -> (u32, u32) {
        let s = self.clamped();
        let (w, h) = (w.max(1) as f64, h.max(1) as f64);
        let factor = match s.basis {
            FilterBasis::Scale => s.scale as f64 / 100.0,
            FilterBasis::Width => s.width as f64 / w,
            FilterBasis::Height => s.height as f64 / h,
            FilterBasis::WidthHeight => (s.width as f64 / w).min(s.height as f64 / h),
        };
        let side = |n: f64| (n * factor).round().clamp(1.0, u32::MAX as f64) as u32;
        (side(w), side(h))
    }
}

/// 用指定的演算法把圖片縮放成 `tw × th`
pub fn resize(image: RgbaImage, tw: u32, th: u32, algo: FilterAlgo) -> RgbaImage {
    let (tw, th) = (tw.max(1), th.max(1));
    if (tw, th) == image.dimensions() {
        return image;
    }
    let shrinking = tw <= image.width() && th <= image.height();
    // image 套件的縮放不考慮透明度：完全透明的像素（顏色多半存成黑色）會被混進邊緣，
    // 半透明的邊緣因此變暗、出現一圈暗邊。所以混合像素前先把顏色乘上透明度，做完再還原。
    // 相近像素不混合像素，HALFTONE 由 fast_image_resize 自己處理透明度，兩者不需要。
    let needs_premultiply = !matches!(algo, FilterAlgo::Nearest | FilterAlgo::Halftone)
        && image.pixels().any(|p| p[3] != 255);
    if needs_premultiply {
        let out = resize_straight_alpha(premultiply(image), tw, th, shrinking, algo);
        return unpremultiply(out);
    }
    resize_straight_alpha(image, tw, th, shrinking, algo)
}

/// 實際的縮放。透明圖由 `resize` 先換成「顏色已乘上透明度」的形式再交進來。
fn resize_straight_alpha(
    image: RgbaImage,
    tw: u32,
    th: u32,
    shrinking: bool,
    algo: FilterAlgo,
) -> RgbaImage {
    match algo {
        FilterAlgo::Nearest => image::imageops::resize(&image, tw, th, FilterType::Nearest),
        FilterAlgo::Bilinear => image::imageops::resize(&image, tw, th, FilterType::Triangle),
        FilterAlgo::Bicubic => image::imageops::resize(&image, tw, th, FilterType::CatmullRom),
        FilterAlgo::Lanczos3 => image::imageops::resize(&image, tw, th, FilterType::Lanczos3),
        FilterAlgo::Halftone => halftone(&image, tw, th)
            .unwrap_or_else(|| image::imageops::resize(&image, tw, th, FilterType::Triangle)),
        FilterAlgo::BoxAverage | FilterAlgo::BoxSharpenWeak | FilterAlgo::BoxSharpenStrong => {
            // 整數格平均只能縮小；放大時沒有「平均」可言，改用線性補正
            let out = if shrinking {
                image::imageops::thumbnail(&image, tw, th)
            } else {
                image::imageops::resize(&image, tw, th, FilterType::Triangle)
            };
            match algo {
                FilterAlgo::BoxSharpenWeak => image::imageops::unsharpen(&out, 0.6, 3),
                FilterAlgo::BoxSharpenStrong => image::imageops::unsharpen(&out, 1.2, 1),
                _ => out,
            }
        }
    }
}

/// 套用明度濾鏡（只改 RGB，透明度不變）。順序：自動色階 → 亮度 → 對比 → Gamma。
/// 全部換算成一張 256 格的對照表，800 萬像素的圖也只要幾毫秒。
pub fn apply_tone(image: &mut RgbaImage, settings: &FilterSettings) {
    let s = settings.clamped();
    if !s.tone_active() {
        return;
    }
    let (lo, hi) = if s.auto_levels {
        auto_levels_range(image)
    } else {
        (0.0, 1.0)
    };
    let brightness = s.brightness as f64 / 200.0; // ±100 → ±0.5
    let c = s.contrast as f64 / 100.0;
    // 對比 +100 約為 10 倍斜率、-100 變成全灰
    let contrast = if c >= 0.0 {
        1.0 / (1.0 - c * 0.9)
    } else {
        1.0 + c
    };
    let inv_gamma = 100.0 / s.gamma as f64;
    let mut lut = [0u8; 256];
    for (i, out) in lut.iter_mut().enumerate() {
        let mut x = i as f64 / 255.0;
        x = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
        x = (x + brightness).clamp(0.0, 1.0);
        x = ((x - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        x = x.powf(inv_gamma);
        *out = (x * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    for p in image.pixels_mut() {
        for c in 0..3 {
            p[c] = lut[p[c] as usize];
        }
    }
}

/// 自動色階的輸入範圍（0～1）：用亮度分布，略過最暗與最亮各 0.5%。
/// 三個色版用同一個範圍，顏色才不會偏移。透明像素不計入。
fn auto_levels_range(image: &RgbaImage) -> (f64, f64) {
    let mut hist = [0u64; 256];
    let mut total = 0u64;
    for p in image.pixels() {
        if p[3] == 0 {
            continue;
        }
        let y = (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000;
        hist[y.min(255) as usize] += 1;
        total += 1;
    }
    if total == 0 {
        return (0.0, 1.0);
    }
    let clip = (total as f64 * AUTO_LEVELS_CLIP) as u64;
    let mut acc = 0;
    let lo = hist
        .iter()
        .position(|&n| {
            acc += n;
            acc > clip
        })
        .unwrap_or(0);
    acc = 0;
    let hi = 255
        - hist
            .iter()
            .rev()
            .position(|&n| {
                acc += n;
                acc > clip
            })
            .unwrap_or(0);
    // 幾乎單色的圖（例如全白頁）不拉伸，避免把雜點放大成滿版
    if hi <= lo + 16 {
        return (0.0, 1.0);
    }
    (lo as f64 / 255.0, hi as f64 / 255.0)
}

/// 把顏色乘上透明度（四捨五入）
fn premultiply(mut image: RgbaImage) -> RgbaImage {
    for p in image.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
        }
    }
    image
}

/// `premultiply` 的反向：顏色除回透明度。完全透明的像素顏色歸零。
fn unpremultiply(mut image: RgbaImage) -> RgbaImage {
    for p in image.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = (p[c] as u32 * 255 + a / 2)
                .checked_div(a)
                .map_or(0, |v| v.min(255) as u8);
        }
    }
    image
}

/// HALFTONE：fast_image_resize 的 Box 卷積，每個輸出像素依它覆蓋原圖的面積比例加權平均
/// （包含只被蓋到一部分的邊界像素）。考慮透明度，半透明邊緣不會出現黑邊。
fn halftone(image: &RgbaImage, tw: u32, th: u32) -> Option<RgbaImage> {
    use fast_image_resize as fr;
    let src = fr::images::ImageRef::new(
        image.width(),
        image.height(),
        image.as_raw(),
        fr::PixelType::U8x4,
    )
    .ok()?;
    let mut dst = fr::images::Image::new(tw, th, fr::PixelType::U8x4);
    let options = fr::ResizeOptions::new()
        .resize_alg(fr::ResizeAlg::Convolution(fr::FilterType::Box))
        .use_alpha(true);
    fr::Resizer::new().resize(&src, &mut dst, &options).ok()?;
    RgbaImage::from_raw(tw, th, dst.into_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(basis: FilterBasis) -> FilterSettings {
        FilterSettings {
            enabled: true,
            scale: 50,
            width: 300,
            height: 200,
            basis,
            algo: FilterAlgo::BoxAverage,
            ..FilterSettings::default()
        }
    }

    fn gray_image(values: &[u8]) -> RgbaImage {
        RgbaImage::from_fn(values.len() as u32, 1, |x, _| {
            let v = values[x as usize];
            image::Rgba([v, v, v, 255])
        })
    }

    fn tone(f: impl FnOnce(&mut FilterSettings)) -> FilterSettings {
        let mut s = FilterSettings {
            tone_enabled: true,
            ..FilterSettings::default()
        };
        f(&mut s);
        s
    }

    #[test]
    fn neutral_tone_leaves_image_unchanged() {
        let original = gray_image(&[0, 37, 128, 200, 255]);
        let mut image = original.clone();
        apply_tone(&mut image, &tone(|_| {}));
        assert_eq!(image, original);
        // 沒有勾選「啟用」時，數值不是預設也不套用
        let mut image = original.clone();
        let mut s = tone(|s| s.brightness = 50);
        s.tone_enabled = false;
        apply_tone(&mut image, &s);
        assert_eq!(image, original);
    }

    #[test]
    fn tone_adjustments_move_values_in_expected_direction() {
        let base = gray_image(&[64, 128, 192]);
        let run = |s: FilterSettings| {
            let mut image = base.clone();
            apply_tone(&mut image, &s);
            image.pixels().map(|p| p[0]).collect::<Vec<_>>()
        };
        let brighter = run(tone(|s| s.brightness = 40));
        assert!(brighter.iter().zip([64, 128, 192]).all(|(a, b)| *a > b));
        let more_contrast = run(tone(|s| s.contrast = 50));
        assert!(more_contrast[0] < 64 && more_contrast[2] > 192);
        assert_eq!(more_contrast[1], 128);
        let gamma_up = run(tone(|s| s.gamma = 200));
        assert!(gamma_up[1] > 128);
        // 透明度不受影響
        let mut image = RgbaImage::from_pixel(1, 1, image::Rgba([100, 100, 100, 77]));
        apply_tone(&mut image, &tone(|s| s.brightness = 100));
        assert_eq!(image.get_pixel(0, 0)[3], 77);
    }

    #[test]
    fn auto_levels_stretches_a_dull_scan() {
        // 偏灰的掃描：最暗 60、最亮 200
        let values: Vec<u8> = (0..=140).map(|v| 60 + v as u8).collect();
        let mut image = gray_image(&values);
        apply_tone(&mut image, &tone(|s| s.auto_levels = true));
        let out: Vec<u8> = image.pixels().map(|p| p[0]).collect();
        assert!(out[0] <= 3, "darkest becomes black: {}", out[0]);
        assert!(*out.last().unwrap() >= 252, "lightest becomes white");
        // 單色頁不拉伸
        let mut flat = gray_image(&[250; 50]);
        apply_tone(&mut flat, &tone(|s| s.auto_levels = true));
        assert!(flat.pixels().all(|p| p[0] == 250));
    }

    #[test]
    fn target_size_follows_basis_and_keeps_aspect() {
        assert_eq!(
            settings(FilterBasis::Scale).target_size(1000, 800),
            (500, 400)
        );
        assert_eq!(
            settings(FilterBasis::Width).target_size(1000, 800),
            (300, 240)
        );
        assert_eq!(
            settings(FilterBasis::Height).target_size(1000, 800),
            (250, 200)
        );
        // 寬 300、長 200 的方框：依長度限制（200/800 比 300/1000 小）
        assert_eq!(
            settings(FilterBasis::WidthHeight).target_size(1000, 800),
            (250, 200)
        );
    }

    #[test]
    fn target_size_is_never_zero_and_clamps_bad_values() {
        let mut s = settings(FilterBasis::Scale);
        s.scale = 0; // 設定檔被改壞
        assert_eq!(s.target_size(1, 1), (1, 1));
        assert_eq!(s.target_size(1000, 10), (100, 1));
    }

    #[test]
    fn every_algorithm_produces_requested_size() {
        let mut image = RgbaImage::new(64, 48);
        for (x, y, p) in image.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 4) as u8, (y * 5) as u8, ((x + y) % 2 * 255) as u8, 255]);
        }
        for algo in FilterAlgo::ALL {
            for (tw, th) in [(23, 17), (130, 97)] {
                let out = resize(image.clone(), tw, th, algo);
                assert_eq!(out.dimensions(), (tw, th), "{algo:?}");
            }
        }
    }

    #[test]
    fn halftone_averages_by_area() {
        // 左半白、右半黑的 4×1 縮成 2×1：每個輸出像素只蓋到同色的兩格
        let mut image = RgbaImage::new(4, 1);
        for x in 0..4 {
            let v = if x < 2 { 255 } else { 0 };
            image.put_pixel(x, 0, image::Rgba([v, v, v, 255]));
        }
        let out = resize(image.clone(), 2, 1, FilterAlgo::Halftone);
        assert_eq!(out.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(out.get_pixel(1, 0).0, [0, 0, 0, 255]);
        // 縮成 1×1：一半白一半黑，面積平均是中間灰
        let out = resize(image, 1, 1, FilterAlgo::Halftone);
        assert!((out.get_pixel(0, 0).0[0] as i32 - 128).abs() <= 1);
    }

    #[test]
    fn codes_round_trip() {
        for algo in FilterAlgo::ALL {
            assert_eq!(FilterAlgo::from_code(algo.code()), Some(algo));
        }
        for basis in FilterBasis::ALL {
            assert_eq!(FilterBasis::from_code(basis.code()), Some(basis));
        }
    }

    #[test]
    fn transparent_edges_do_not_darken() {
        // 白色不透明像素旁邊接完全透明（顏色存成黑色）的像素：
        // 縮成一個像素後應該是半透明的白色，而不是半透明的灰色
        let mut img = RgbaImage::new(4, 1);
        for x in 0..2 {
            img.put_pixel(x, 0, image::Rgba([255, 255, 255, 255]));
        }
        for algo in FilterAlgo::ALL {
            if algo == FilterAlgo::Nearest {
                continue;
            }
            let out = resize(img.clone(), 2, 1, algo);
            for p in out.pixels().filter(|p| p[3] > 0) {
                assert!(p[0] >= 250, "{algo:?} darkened the edge: {p:?}");
            }
        }
    }
}
